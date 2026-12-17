/**
 * Windows NTFS DACLs, extended POSIX.1e ACLs, extended attributes (`xattr`),
 * and basic mode metadata.
 *
 * Basic Unix permissions are already handled by `chmod` / `chown` (`node:fs` or
 * `setModeSync()`); `vael:fs/acl` brings native **Windows NTFS DACLs**
 * (`scheme: "windows"`, `icacls`-equivalent access control) alongside Linux
 * POSIX.1e ACLs (`user:<uid>` / `group:<gid>`) and `xattr` support.
 *
 * Available in both native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`)
 * runtimes; not available on `wasm32` / `virtual-fs`. Every operation is
 * synchronous (`*Sync` only) and runs on the engine thread. On Windows, principals
 * must be passed strictly as locale-independent SID strings (parsed via
 * `ConvertStringSidToSidW`, e.g. `"S-1-5-18"`, `"S-1-5-32-544"`, or
 * `"S-1-5-21-..."`, matching `icacls *S-1-5-...` without `*` — account names
 * are not resolved). Refuses symbolic links by default
 * (`followSymlinks: false`) with `"VAEL_FS_ACL_SYMLINK_REFUSED"`. Unsupported
 * operations fail explicitly with `"VAEL_FS_ACL_UNSUPPORTED"`. Never installed
 * on `globalThis` — import explicitly from `"vael:fs/acl"`.
 *
 * @example
 * Windows NTFS `chmod 600` equivalent (lock down a private key / service secret to SYSTEM + one user SID):
 * ```ts
 * import { setAclSync } from "vael:fs/acl";
 *
 * // On NTFS, POSIX `chmod` is a no-op for security boundaries.
 * // Equivalent to:
 * //   icacls C:\secrets\id_ed25519 /inheritance:r /grant:r "*S-1-5-18:(F)" "*S-1-5-21-...:(R)"
 * setAclSync("C:\\secrets\\id_ed25519", [
 *   // SYSTEM: Full Control (F) = 0x001f01ff
 *   { principal: "S-1-5-18", allow: true, read: true, write: true, execute: true, rawMask: 0x001f01ff },
 *   // Owning Windows user SID: Read (R) = 0x00120089 (synthesized when `rawMask` is omitted)
 *   { principal: "S-1-5-21-3623811015-3361044348-30300820-1001", allow: true, read: true, write: false, execute: false },
 * ], { scheme: "windows", replace: true });
 * ```
 *
 * @example
 * Cross-platform capability dispatch (Windows NTFS DACLs first, POSIX.1e ACLs fallback):
 * ```ts
 * import { capabilities, getAclSync, setAclSync } from "vael:fs/acl";
 *
 * const caps = capabilities();
 * if (caps.windowsDacl) {
 *   setAclSync("C:\\app\\secret.txt", [
 *     { principal: "S-1-5-18", allow: true, read: true, write: true, execute: true, rawMask: 0x001f01ff },
 *     { principal: "S-1-5-32-544", allow: true, read: true, write: true, execute: true, rawMask: 0x001f01ff },
 *   ], { scheme: "windows", replace: true });
 *   console.log(getAclSync("C:\\app\\secret.txt").entries);
 * } else if (caps.posixAcl) {
 *   setAclSync("./secret.txt", [
 *     { principal: "owner", read: true, write: true, execute: false },
 *     { principal: "group", read: false, write: false, execute: false },
 *     { principal: "other", read: false, write: false, execute: false },
 *     { principal: "user:1000", read: true, write: false, execute: false },
 *   ], { scheme: "posix" });
 * }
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
     * Principal identifier.
     *
     * On Windows, this is strictly a locale-independent SID string formatted by
     * `ConvertSidToStringSidW` (for example `"S-1-5-18"` for SYSTEM,
     * `"S-1-5-32-544"` for Administrators, `"S-1-5-32-545"` for Users,
     * `"S-1-5-11"` for Authenticated Users, `"S-1-1-0"` for Everyone, or
     * `"S-1-5-21-..."` for a domain/local account).
     * On POSIX, one of `"owner"`, `"group"`, `"other"`, `"mask"`,
     * `"user:<uid>"`, or `"group:<gid>"`.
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
     * on Windows such as `0x001f01ff` `(F)`, `0x001301bf` `(M)`,
     * `0x001200a9` `(RX)`, or `0x00120089` `(R)`), or `null` if absent.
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
     * Principal identifier.
     *
     * On Windows, strictly a SID string accepted by `ConvertStringSidToSidW`
     * (e.g. `"S-1-5-18"`, `"S-1-5-32-544"`, `"S-1-5-32-545"`, `"S-1-5-11"`,
     * `"S-1-1-0"`, or `"S-1-5-21-..."`, matching `icacls *S-1-5-...` without
     * the `*`). Account names such as `"Administrators"` are **not** resolved
     * and fail with `"VAEL_FS_ACL_INVALID_ARGUMENT"`.
     * On POSIX, one of `"owner"`, `"group"`, `"other"`, `"mask"`,
     * `"user:<uid>"`, or `"group:<gid>"`.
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
     * On Windows, when `rawMask` is omitted, the mask is synthesized from
     * `FILE_GENERIC_READ` (`0x00120089`), `FILE_GENERIC_WRITE` (`0x00120116`),
     * and `FILE_GENERIC_EXECUTE` (`0x001200a0`) — for example
     * `{ read: true, write: false, execute: true }` yields `0x001200a9` `(RX)`.
     * Supply `rawMask` for exact masks such as `(F)` Full Control
     * (`0x001f01ff`) or `(M)` Modify (`0x001301bf`).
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
   * console.log(caps.platform, caps.windowsDacl, caps.posixMode, caps.posixAcl, caps.xattr);
   * if (caps.windowsDacl) {
   *   console.log("Use SID-based Windows DACL entries via getAclSync/setAclSync");
   * } else if (caps.posixMode) {
   *   console.log("Use POSIX mode bits via getModeSync/setModeSync");
   * }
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
   * Windows read-only attribute inspection (`owner`/`group` are `null`; use `getAclSync()` for NTFS DACLs):
   * ```ts
   * import { getModeSync } from "vael:fs/acl";
   *
   * const info = getModeSync("C:\\app\\config.json");
   * console.log(info.readonly, info.permissions.toString(8), info.owner);
   * ```
   * @example
   * POSIX mode and ownership inspection:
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
   * Windows read-only attribute mapping (only toggles the NTFS read-only bit; use `setAclSync()` for NTFS DACLs):
   * ```ts
   * import { getModeSync, setModeSync } from "vael:fs/acl";
   *
   * setModeSync("C:\\app\\config.json", 0o444); // sets readonly: true
   * console.log(getModeSync("C:\\app\\config.json").readonly);
   * setModeSync("C:\\app\\config.json", 0o644); // clears readonly
   * ```
   * @example
   * POSIX mode bits (basic Unix permissions are also available via `node:fs` `chmodSync`):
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
   * Windows NTFS DACL inspection (SIDs, allow/deny ACEs, and Win32 `ACCESS_MASK`):
   * ```ts
   * import { getAclSync } from "vael:fs/acl";
   *
   * // Common Windows ACCESS_MASK values in `entry.rawMask`:
   * //   0x001f01ff = (F) Full Control, 0x001301bf = (M) Modify,
   * //   0x001200a9 = (RX) Read+Execute, 0x00120089 = (R) Read
   * const acl = getAclSync("C:\\secrets\\api.key");
   * if (acl.scheme === "windows") {
   *   for (const entry of acl.entries) {
   *     const kind = entry.allow ? "ALLOW" : "DENY";
   *     const hex = entry.rawMask?.toString(16);
   *     console.log(entry.principal, kind, entry.read, entry.write, entry.execute, hex ? `0x${hex}` : "none");
   *   }
   * }
   * ```
   * @example
   * POSIX.1e extended ACL inspection (`user:<uid>` / `group:<gid>` on Linux):
   * ```ts
   * import { getAclSync } from "vael:fs/acl";
   *
   * const acl = getAclSync("./shared.conf");
   * console.log(acl.scheme, acl.entries.filter((e) => e.principal.includes(":")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getAclSync(path: string, options?: AclPathOptions): AclInfo;

  /**
   * Synchronously update the ACL of `path`.
   *
   * On Windows, principals must be locale-independent SID strings parsed via
   * `ConvertStringSidToSidW` (account names are not resolved); `replace: true`
   * (default) writes a protected DACL stripping inherited ACEs (like
   * `icacls /inheritance:r`), `replace: false` merges explicit ACEs without
   * stripping existing explicit ACEs (like `icacls /grant`), and explicit deny
   * ACEs (`allow: false`) are automatically placed before allow ACEs in
   * canonical Windows NT order. When `rawMask` is omitted on Windows, it is
   * synthesized from `FILE_GENERIC_READ` (`0x00120089`), `FILE_GENERIC_WRITE`
   * (`0x00120116`), and `FILE_GENERIC_EXECUTE` (`0x001200a0`).
   *
   * Refuses symbolic links with `"VAEL_FS_ACL_SYMLINK_REFUSED"` when
   * `options.followSymlinks` is `false` (default), and rejects unsupported
   * schemes, invalid SIDs, POSIX deny ACEs, or unsupported extended entries.
   *
   * @param path Target filesystem path.
   * @param entries ACL entries to apply.
   * @param options Optional scheme, replace mode, and symlink-handling options.
   * @throws {TypeError} on wrong argument types.
   * @throws {AclError} on invalid argument/SID, symlink refusal, unsupported scheme/entry, or I/O error.
   * @example
   * Windows — Protected DACL lockdown + explicit deny (`icacls /inheritance:r /grant:r` + `/deny`):
   * ```ts
   * import { setAclSync } from "vael:fs/acl";
   *
   * // Equivalent to:
   * //   icacls C:\secrets\api.key /inheritance:r /grant:r "*S-1-5-18:(F)" "*S-1-5-32-544:(F)"
   * //   icacls C:\secrets\api.key /deny "*S-1-1-0:(W)"
   * // Canonical NT deny-before-allow ordering is enforced automatically regardless of input order.
   * setAclSync("C:\\secrets\\api.key", [
   *   { principal: "S-1-5-18", allow: true, read: true, write: true, execute: true, rawMask: 0x001f01ff }, // SYSTEM (F)
   *   { principal: "S-1-5-32-544", allow: true, read: true, write: true, execute: true, rawMask: 0x001f01ff }, // Administrators (F)
   *   { principal: "S-1-1-0", allow: false, read: false, write: true, execute: false }, // Deny Everyone Write
   * ], { scheme: "windows", replace: true });
   * ```
   * @example
   * Windows — User-account SID lockdown (`chmod 600` equivalent for OpenSSH keys / service secrets):
   * ```ts
   * import { setAclSync } from "vael:fs/acl";
   *
   * // Locks down a key file to SYSTEM + a single Windows user SID with Modify (M = 0x001301bf).
   * setAclSync("C:\\Users\\alice\\.ssh\\id_ed25519", [
   *   { principal: "S-1-5-18", allow: true, read: true, write: true, execute: true, rawMask: 0x001f01ff },
   *   { principal: "S-1-5-21-3623811015-3361044348-30300820-1001", allow: true, read: true, write: true, execute: true, rawMask: 0x001301bf },
   * ], { scheme: "windows", replace: true });
   * ```
   * @example
   * Windows — Merge into existing DACL (`icacls /grant`) with synthesized vs. explicit `rawMask`:
   * ```ts
   * import { setAclSync } from "vael:fs/acl";
   *
   * // Equivalent to:
   * //   icacls C:\app\data.db /grant "*S-1-5-32-545:(RX)" "*S-1-5-11:(R)"
   * // `replace: false` preserves existing explicit ACEs; omitting `rawMask` on
   * // `{ read: true, write: false, execute: true }` synthesizes `0x001200a9` (RX).
   * setAclSync("C:\\app\\data.db", [
   *   { principal: "S-1-5-32-545", allow: true, read: true, write: false, execute: true }, // Built-in Users (RX = 0x001200a9)
   *   { principal: "S-1-5-11", allow: true, read: true, write: false, execute: false, rawMask: 0x00120089 }, // Authenticated Users (R)
   * ], { scheme: "windows", replace: false });
   * ```
   * @example
   * POSIX.1e — Grant extended ACL access (`user:<uid>` / `group:<gid>` on Linux):
   * ```ts
   * import { setAclSync } from "vael:fs/acl";
   *
   * setAclSync("./shared.conf", [
   *   { principal: "owner", read: true, write: true, execute: false },
   *   { principal: "group", read: true, write: false, execute: false },
   *   { principal: "other", read: false, write: false, execute: false },
   *   { principal: "user:1000", read: true, write: true, execute: false },
   *   { principal: "group:42", read: true, write: false, execute: false },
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
