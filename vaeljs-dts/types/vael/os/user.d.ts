/**
 * Operating system user, group, and privilege elevation queries.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). Backed by thread-safe
 * reentrant POSIX `getpw*_r`/`getgr*_r`/`getgroups`/`getgrouplist`/`geteuid` on
 * Unix and Win32 access token and account SID APIs on Windows. Installs no
 * globals.
 *
 * @example
 * ```ts
 * import { current, groups, isElevated, lookup, lookupGroup } from "vael:os/user";
 *
 * const me = current();
 * console.log(me.username, isElevated(), groups().length);
 * console.log(lookup(me.username)?.username, lookupGroup("root"));
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:os/user" {
  /**
   * Frozen operating system group descriptor.
   *
   * On Unix, `gid` is populated and `sid`/`domain` are `null`. On Windows,
   * `sid` and `domain` are populated when available and `gid` is `null`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface OsGroup {
    /**
     * Group account name (or numeric/SID fallback if unmapped).
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Numeric POSIX group ID, or `null` on Windows.
     *
     * @since 0.0.0-alpha.8
     */
    readonly gid: number | null;

    /**
     * Windows Security Identifier string (`"S-1-..."`), or `null` on Unix.
     *
     * @since 0.0.0-alpha.8
     */
    readonly sid: string | null;

    /**
     * Windows account domain name, or `null` on Unix / when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly domain: string | null;
  }

  /**
   * Frozen operating system user descriptor.
   *
   * On Unix, `uid`, `gid`, `homeDir`, `shell`, and `primaryGroup` are
   * populated from the system user database. On Windows, `sid`, `domain`,
   * `homeDir`, and `primaryGroup` are populated from the active access token and
   * account directory.
   *
   * @since 0.0.0-alpha.8
   */
  export interface OsUser {
    /**
     * Login or account username.
     *
     * @since 0.0.0-alpha.8
     */
    readonly username: string;

    /**
     * Numeric POSIX user ID, or `null` on Windows.
     *
     * @since 0.0.0-alpha.8
     */
    readonly uid: number | null;

    /**
     * Numeric POSIX primary group ID, or `null` on Windows.
     *
     * @since 0.0.0-alpha.8
     */
    readonly gid: number | null;

    /**
     * Windows user SID string (`"S-1-..."`), or `null` on Unix.
     *
     * @since 0.0.0-alpha.8
     */
    readonly sid: string | null;

    /**
     * Windows account domain name, or `null` on Unix / when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly domain: string | null;

    /**
     * Display or GECOS full name, or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly fullName: string | null;

    /**
     * User home directory path, or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly homeDir: string | null;

    /**
     * Login shell path on Unix, or `null` on Windows / when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly shell: string | null;

    /**
     * Primary group descriptor, or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly primaryGroup: OsGroup | null;
  }

  /**
   * Return the current effective OS user as a frozen `OsUser` record.
   *
   * @returns Frozen `OsUser` record for the effective caller.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when the host user lookup fails.
   *
   * @example
   * ```ts
   * import { current } from "vael:os/user";
   *
   * const me = current();
   * console.log(me.username, me.uid, me.sid);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function current(): OsUser;

  /**
   * Look up a user account by username, numeric UID (Unix), or SID /
   * `DOMAIN\user` (Windows).
   *
   * @param nameOrId Username, numeric UID, or Windows SID string (`"S-1-..."`).
   * @returns Frozen `OsUser` record, or `null` if no matching account exists.
   * @throws {TypeError} when `nameOrId` is not a string or number, or contains
   *   NUL bytes.
   * @throws {RangeError} when `nameOrId` is not a non-negative 32-bit integer.
   *
   * @example
   * ```ts
   * import { current, lookup } from "vael:os/user";
   *
   * const me = current();
   * console.log(lookup(me.username)?.username);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function lookup(nameOrId: string | number): OsUser | null;

  /**
   * Look up a group by group name, numeric GID (Unix), or SID /
   * `DOMAIN\group` (Windows).
   *
   * @param nameOrId Group name, numeric GID, or Windows SID string (`"S-1-..."`).
   * @returns Frozen `OsGroup` record, or `null` if no matching group exists.
   * @throws {TypeError} when `nameOrId` is not a string or number, or contains
   *   NUL bytes.
   * @throws {RangeError} when `nameOrId` is not a non-negative 32-bit integer.
   *
   * @example
   * ```ts
   * import { current, lookupGroup } from "vael:os/user";
   *
   * const pg = current().primaryGroup;
   * console.log(pg ? lookupGroup(pg.name)?.name : null);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function lookupGroup(nameOrId: string | number): OsGroup | null;

  /**
   * Return the primary and supplementary groups for the current effective user
   * or the specified `username`.
   *
   * On Windows, group enumeration inspects the active Win32 access token
   * (`TokenGroups`) and therefore only returns groups when `username` is
   * omitted or matches the current token user (by account name,
   * `DOMAIN\username`, or SID); queries for any other account return `[]`
   * (full local group enumeration lives in `vael:win32/accounts`).
   *
   * @param username Optional username; defaults to the current effective user.
   * @returns Frozen array of frozen `OsGroup` records (empty if `username` does
   *   not exist, or on Windows when `username` is not the current token user).
   * @throws {TypeError} when `username` is provided and is not a string (or
   *   contains NUL bytes).
   *
   * @example
   * ```ts
   * import { groups } from "vael:os/user";
   *
   * for (const grp of groups()) {
   *   console.log(grp.name);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function groups(username?: string): OsGroup[];

  /**
   * Off-thread variant of current. NSS lookups do not run on the JS thread.
   *
   * @example
   * ```ts
   * import { currentAsync } from "vael:os/user";
   * console.log((await currentAsync()).username);
   * ```
   */
  export function currentAsync(): Promise<OsUser>;
  /**
   * Off-thread variant of lookup. Windows numeric ids return null; use a name or SID.
   *
   * @example
   * ```ts
   * import { lookupAsync } from "vael:os/user";
   * console.log(await lookupAsync("root"));
   * ```
   */
  export function lookupAsync(nameOrId: string | number): Promise<OsUser | null>;
  /**
   * Off-thread variant of lookupGroup.
   *
   * @example
   * ```ts
   * import { lookupGroupAsync } from "vael:os/user";
   * console.log(await lookupGroupAsync("wheel"));
   * ```
   */
  export function lookupGroupAsync(nameOrId: string | number): Promise<OsGroup | null>;
  /**
   * Off-thread variant of groups. Returns OsGroup records, not the number[]
   * from vael:unix/user.groups.
   *
   * @example
   * ```ts
   * import { groupsAsync } from "vael:os/user";
   * console.log((await groupsAsync()).length);
   * ```
   */
  export function groupsAsync(username?: string): Promise<OsGroup[]>;

  /**
   * Return `true` when the caller is running with elevated privileges
   * (`geteuid() === 0` on Unix; `TokenElevation` on Windows).
   *
   * @returns `true` if elevated, `false` otherwise.
   * @throws {TypeError} when any argument is supplied.
   *
   * @example
   * ```ts
   * import { isElevated } from "vael:os/user";
   *
   * console.log(`Elevated: ${isElevated()}`);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isElevated(): boolean;
}
