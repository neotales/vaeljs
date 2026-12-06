/**
 * Cross-platform POSIX permission modes, POSIX.1e ACLs, Windows DACLs, and
 * extended attributes (`xattr`).
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Exposes `capabilities()` for feature detection and refuses symbolic links
 * by default (`followSymlinks: false`) with `"VAEL_FS_ACL_SYMLINK_REFUSED"`.
 * Unsupported operations on a host OS or filesystem fail explicitly with
 * `"VAEL_FS_ACL_UNSUPPORTED"`. Never installed on `globalThis` — import
 * explicitly from `"vael:fs/acl"`.
 *
 * @example
 * ```ts
 * import { capabilities, getAclSync, getModeSync, setModeSync } from "vael:fs/acl";
 *
 * const caps = capabilities();
 * if (caps.posixMode) {
 *   setModeSync("./secret.txt", 0o600);
 *   console.log(getModeSync("./secret.txt").permissions.toString(8));
 * }
 * console.log(getAclSync("./secret.txt").scheme);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:fs/acl" {
  /**
   * Stable machine-readable `VAEL_FS_ACL_*` error codes exposed on
   * `AclError.code`.
   *
   * @since 0.0.0-alpha.2
   */
  export type AclErrorCode =
    | "VAEL_FS_ACL_NOT_FOUND"
    | "VAEL_FS_ACL_PERMISSION_DENIED"
    | "VAEL_FS_ACL_INVALID_ARGUMENT"
    | "VAEL_FS_ACL_UNSUPPORTED"
    | "VAEL_FS_ACL_SYMLINK_REFUSED"
    | "VAEL_FS_ACL_LIMIT_EXCEEDED"
    | "VAEL_FS_ACL_IO";

  /**
   * Host ACL and extended-attribute capability flags returned by
   * `capabilities()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AclCapabilities {
    /**
     * Host operating system identifier (such as `"linux"`, `"macos"`, or
     * `"windows"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly platform: string;

    /**
     * Whether POSIX mode permission bits (`0o7777`) are natively supported.
     *
     * @since 0.0.0-alpha.2
     */
    readonly posixMode: boolean;

    /**
     * Whether extended POSIX.1e ACLs (`system.posix_acl_access`) are supported.
     *
     * @since 0.0.0-alpha.2
     */
    readonly posixAcl: boolean;

    /**
     * Whether extended attributes (`listXattrsSync` / `getXattrSync` /
     * `setXattrSync` / `removeXattrSync`) are supported on the host OS.
     *
     * @since 0.0.0-alpha.2
     */
    readonly xattr: boolean;

    /**
     * Whether Windows Discretionary Access Control Lists (DACLs) are supported.
     *
     * @since 0.0.0-alpha.2
     */
    readonly windowsDacl: boolean;
  }

  /**
   * Path-traversal and symlink-handling options shared by `vael:fs/acl`
   * operations.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AclPathOptions {
    /**
     * Follow symbolic links instead of acting on or refusing the link itself
     * (default `false`).
     *
     * @since 0.0.0-alpha.2
     */
    followSymlinks?: boolean;
  }

  /**
   * Options controlling `setAclSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SetAclOptions extends AclPathOptions {
    /**
     * Expected ACL scheme (`"posix"` or `"windows"`); fails with
     * `"VAEL_FS_ACL_UNSUPPORTED"` if unsupported on the host OS.
     *
     * @since 0.0.0-alpha.2
     */
    scheme?: AclScheme;

    /**
     * Replace existing ACL entries rather than merging (default `true`).
     *
     * @since 0.0.0-alpha.2
     */
    replace?: boolean;
  }

  /**
   * Snapshot file mode and ownership metadata returned by `getModeSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ModeInfo {
    /**
     * Full raw OS mode word (`st_mode` on Unix, basic mask on Windows).
     *
     * @since 0.0.0-alpha.2
     */
    readonly mode: number;

    /**
     * Permission and special mode bits masked to `0o7777`.
     *
     * @since 0.0.0-alpha.2
     */
    readonly permissions: number;

    /**
     * Numeric owning user ID (`uid`) on Unix, or `null` on Windows.
     *
     * @since 0.0.0-alpha.2
     */
    readonly owner: number | null;

    /**
     * Numeric owning group ID (`gid`) on Unix, or `null` on Windows.
     *
     * @since 0.0.0-alpha.2
     */
    readonly group: number | null;

    /**
     * Whether the filesystem entry is marked read-only.
     *
     * @since 0.0.0-alpha.2
     */
    readonly readonly: boolean;
  }

  /**
   * Platform ACL scheme identifier (`"posix"` or `"windows"`).
   *
   * @since 0.0.0-alpha.2
   */
  export type AclScheme = "posix" | "windows";

  /**
   * Frozen cross-platform ACL entry returned inside `AclInfo.entries`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AclEntry {
    /**
     * Principal identifier (`"owner"`, `"group"`, `"other"`, `"mask"`,
     * `"user:<uid>"`, `"group:<gid>"` on POSIX; SID string on Windows).
     *
     * @since 0.0.0-alpha.2
     */
    readonly principal: string;

    /**
     * `true` for allow ACEs, `false` for deny ACEs (unsupported on POSIX).
     *
     * @since 0.0.0-alpha.2
     */
    readonly allow: boolean;

    /**
     * Read access granted (or denied when `allow` is `false`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly read: boolean;

    /**
     * Write access granted (or denied when `allow` is `false`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly write: boolean;

    /**
     * Execute/traverse access granted (or denied when `allow` is `false`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly execute: boolean;

    /**
     * Optional platform-native bitmask (`0..=7` on POSIX, Win32 `ACCESS_MASK`
     * on Windows), or `null` if absent.
     *
     * @since 0.0.0-alpha.2
     */
    readonly rawMask: number | null;
  }

  /**
   * Input ACL entry accepted by `setAclSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AclEntryInput {
    /**
     * Principal identifier (`"owner"`, `"group"`, `"other"`, `"mask"`,
     * `"user:<uid>"`, `"group:<gid>"` on POSIX; SID string on Windows).
     *
     * @since 0.0.0-alpha.2
     */
    principal: string;

    /**
     * `true` for allow ACEs, `false` for deny ACEs (default `true`; deny ACEs
     * are unsupported on POSIX).
     *
     * @since 0.0.0-alpha.2
     */
    allow?: boolean;

    /**
     * Read permission bit.
     *
     * @since 0.0.0-alpha.2
     */
    read: boolean;

    /**
     * Write permission bit.
     *
     * @since 0.0.0-alpha.2
     */
    write: boolean;

    /**
     * Execute/traverse permission bit.
     *
     * @since 0.0.0-alpha.2
     */
    execute: boolean;

    /**
     * Optional platform-native bitmask (`0..=7` on POSIX, Win32 `ACCESS_MASK`
     * on Windows).
     *
     * @since 0.0.0-alpha.2
     */
    rawMask?: number | null;
  }

  /**
   * Snapshot ACL information returned by `getAclSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AclInfo {
    /**
     * Platform ACL scheme (`"posix"` or `"windows"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly scheme: AclScheme;

    /**
     * POSIX mode bits (`0o7777`) when available on Unix, or `null` on Windows.
     *
     * @since 0.0.0-alpha.2
     */
    readonly mode: number | null;

    /**
     * Frozen ordered array of ACL entries.
     *
     * @since 0.0.0-alpha.2
     */
    readonly entries: readonly AclEntry[];
  }

  /**
   * Error thrown by `vael:fs/acl` operations carrying a stable
   * `VAEL_FS_ACL_*` error code.
   *
   * @since 0.0.0-alpha.2
   */
  export class AclError extends Error {
    /**
     * Error name (`"AclError"`).
     *
     * @since 0.0.0-alpha.2
     */
    override name: "AclError";

    /**
     * Machine-readable `VAEL_FS_ACL_*` error classification.
     *
     * @since 0.0.0-alpha.2
     */
    code: AclErrorCode;

    /**
     * Construct an `AclError`.
     *
     * @param code Machine-readable `AclErrorCode`.
     * @param message Human-readable error message.
     * @example
     * ```ts
     * import { AclError } from "vael:fs/acl";
     *
     * const err = new AclError("VAEL_FS_ACL_SYMLINK_REFUSED", "refused symlink target");
     * console.log(err.name, err.code);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(code: AclErrorCode, message: string);
  }

  /**
   * Return the frozen host capability flags for `vael:fs/acl`.
   *
   * @returns Frozen `AclCapabilities` object describing supported host features.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { capabilities } from "vael:fs/acl";
   *
   * const caps = capabilities();
   * console.log(caps.platform, caps.posixMode, caps.xattr);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function capabilities(): AclCapabilities;

  /**
   * Synchronously read file mode and ownership metadata for `path`.
   *
   * When `options.followSymlinks` is `false` (default), inspects the link
   * itself without dereferencing.
   *
   * @param path Target filesystem path.
   * @param options Optional symlink-handling options.
   * @returns Frozen `ModeInfo` snapshot.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on invalid path, missing target, permission error, or I/O failure.
   * @example
   * ```ts
   * import { getModeSync } from "vael:fs/acl";
   *
   * const info = getModeSync("./secret.txt");
   * console.log(info.permissions.toString(8), info.owner, info.readonly);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getModeSync(path: string, options?: AclPathOptions): ModeInfo;

  /**
   * Synchronously set POSIX mode permission bits (`0o0000..=0o7777`) on `path`.
   *
   * Refuses symbolic links with `"VAEL_FS_ACL_SYMLINK_REFUSED"` when
   * `options.followSymlinks` is `false` (default). On Windows, special bits
   * (`mode & ~0o777`) fail with `"VAEL_FS_ACL_UNSUPPORTED"` and owner write
   * (`0o200`) maps to the read-only attribute.
   *
   * @param path Target filesystem path.
   * @param mode Integer permission mask in `0o0000..=0o7777`.
   * @param options Optional symlink-handling options.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on invalid mode/path, symlink refusal, unsupported bits, or I/O error.
   * @example
   * ```ts
   * import { setModeSync } from "vael:fs/acl";
   *
   * setModeSync("./deploy.key", 0o600);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setModeSync(path: string, mode: number, options?: AclPathOptions): void;

  /**
   * Synchronously inspect the ACL of `path`.
   *
   * Returns `"posix"` entries on Unix (plus Linux `system.posix_acl_access`
   * entries when present) or `"windows"` DACL entries on Windows.
   *
   * @param path Target filesystem path.
   * @param options Optional symlink-handling options.
   * @returns Frozen `AclInfo` snapshot.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on invalid path, missing target, permission error, or unsupported OS.
   * @example
   * ```ts
   * import { getAclSync } from "vael:fs/acl";
   *
   * const acl = getAclSync("./secret.txt");
   * console.log(acl.scheme, acl.entries.length);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getAclSync(path: string, options?: AclPathOptions): AclInfo;

  /**
   * Synchronously update the ACL of `path`.
   *
   * Refuses symbolic links with `"VAEL_FS_ACL_SYMLINK_REFUSED"` when
   * `options.followSymlinks` is `false` (default), and rejects unsupported
   * schemes, POSIX deny ACEs, or unsupported extended entries with
   * `"VAEL_FS_ACL_UNSUPPORTED"`.
   *
   * @param path Target filesystem path.
   * @param entries ACL entries to apply.
   * @param options Optional scheme, replace mode, and symlink-handling options.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on invalid argument, symlink refusal, unsupported scheme/entry, or I/O error.
   * @example
   * ```ts
   * import { setAclSync } from "vael:fs/acl";
   *
   * setAclSync("./secret.txt", [
   *   { principal: "owner", read: true, write: true, execute: false },
   *   { principal: "group", read: false, write: false, execute: false },
   *   { principal: "other", read: false, write: false, execute: false },
   * ], { scheme: "posix" });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setAclSync(
    path: string,
    entries: readonly AclEntryInput[],
    options?: SetAclOptions,
  ): void;

  /**
   * Synchronously list all extended attribute (`xattr`) names on `path`,
   * sorted lexicographically.
   *
   * Fails with `"VAEL_FS_ACL_UNSUPPORTED"` on platforms or filesystems without
   * extended attribute support.
   *
   * @param path Target filesystem path.
   * @param options Optional symlink-handling options.
   * @returns Sorted array of extended attribute names.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on unsupported OS/filesystem, missing path, limit exceeded, or I/O error.
   * @example
   * ```ts
   * import { capabilities, listXattrsSync } from "vael:fs/acl";
   *
   * if (capabilities().xattr) {
   *   console.log(listXattrsSync("./artifact.bin"));
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function listXattrsSync(path: string, options?: AclPathOptions): string[];

  /**
   * Synchronously read the raw bytes of extended attribute `name` on `path`.
   *
   * Returns `null` when the attribute is absent.
   *
   * @param path Target filesystem path.
   * @param name Extended attribute name.
   * @param options Optional symlink-handling options.
   * @returns Raw attribute bytes, or `null` if absent.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on unsupported OS/filesystem, invalid name/path, limit exceeded, or I/O error.
   * @example
   * ```ts
   * import { getXattrSync } from "vael:fs/acl";
   *
   * const raw = getXattrSync("./artifact.bin", "user.checksum");
   * console.log(raw ? raw.byteLength : null);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getXattrSync(
    path: string,
    name: string,
    options?: AclPathOptions,
  ): Uint8Array | null;

  /**
   * Synchronously set extended attribute `name` to `value` on `path`.
   *
   * Refuses symbolic links with `"VAEL_FS_ACL_SYMLINK_REFUSED"` when
   * `options.followSymlinks` is `false` (default).
   *
   * @param path Target filesystem path.
   * @param name Extended attribute name.
   * @param value Attribute value bytes or UTF-8 string (max 64 KiB).
   * @param options Optional symlink-handling options.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on unsupported OS/filesystem, symlink refusal, limit exceeded, or I/O error.
   * @example
   * ```ts
   * import { setXattrSync } from "vael:fs/acl";
   *
   * setXattrSync("./artifact.bin", "user.origin", "ci-build-42");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setXattrSync(
    path: string,
    name: string,
    value: Uint8Array | string,
    options?: AclPathOptions,
  ): void;

  /**
   * Synchronously remove extended attribute `name` from `path`.
   *
   * Refuses symbolic links with `"VAEL_FS_ACL_SYMLINK_REFUSED"` when
   * `options.followSymlinks` is `false` (default), and throws
   * `"VAEL_FS_ACL_NOT_FOUND"` when the attribute does not exist.
   *
   * @param path Target filesystem path.
   * @param name Extended attribute name.
   * @param options Optional symlink-handling options.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on unsupported OS/filesystem, symlink refusal, missing attribute, or I/O error.
   * @example
   * ```ts
   * import { removeXattrSync } from "vael:fs/acl";
   *
   * removeXattrSync("./artifact.bin", "user.origin");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function removeXattrSync(path: string, name: string, options?: AclPathOptions): void;
}
