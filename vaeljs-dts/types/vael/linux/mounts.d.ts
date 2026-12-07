/**
 * Bounded `/proc/self/mountinfo` parser and active mount point lookup.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on Linux hosts (`parseMountinfo()` works on all platforms). On non-Linux
 * hosts, `isAvailable()` returns `false` and `list` / `findMount` reject/throw
 * with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. Installs no globals.
 *
 * @example
 * ```ts
 * import { findMount, isAvailable, list } from "vael:linux/mounts";
 *
 * if (isAvailable()) {
 *   const all = await list();
 *   const root = await findMount("/");
 *   console.log(all.length, root?.fsType);
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:linux/mounts" {
  /**
   * Parsed `/proc/self/mountinfo` entry with octal escapes (`\040`, `\011`,
   * `\012`, `\134`) decoded.
   *
   * @since 0.0.0-alpha.8
   */
  export interface MountInfo {
    /**
     * Unique mount identifier.
     *
     * @since 0.0.0-alpha.8
     */
    readonly mountId: number;

    /**
     * Parent mount identifier.
     *
     * @since 0.0.0-alpha.8
     */
    readonly parentId: number;

    /**
     * Device major number.
     *
     * @since 0.0.0-alpha.8
     */
    readonly major: number;

    /**
     * Device minor number.
     *
     * @since 0.0.0-alpha.8
     */
    readonly minor: number;

    /**
     * Root path within the mounted filesystem.
     *
     * @since 0.0.0-alpha.8
     */
    readonly root: string;

    /**
     * Mount point path relative to the caller's root.
     *
     * @since 0.0.0-alpha.8
     */
    readonly mountPoint: string;

    /**
     * Per-mount options (for example `["rw", "relatime"]`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly mountOptions: readonly string[];

    /**
     * Optional tagged fields preceding `-` (for example `["shared:1"]`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly optionalFields: readonly string[];

    /**
     * Filesystem type (for example `"ext4"`, `"tmpfs"`, `"btrfs"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly fsType: string;

    /**
     * Mount source (for example `"/dev/nvme0n1p2"`, `"tmpfs"`, or `""`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly source: string;

    /**
     * Superblock mount options.
     *
     * @since 0.0.0-alpha.8
     */
    readonly superOptions: readonly string[];
  }

  /**
   * Return `true` when `/proc/self/mountinfo` is available on this Linux host.
   *
   * @returns `true` on Linux hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:linux/mounts";
   *
   * console.log(isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously read and parse `/proc/self/mountinfo`.
   *
   * @returns Promise resolving to an array of `MountInfo` entries.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"` (exceeds `8 MiB` or `16_384` entries),
   *   `"VAEL_LINUX_INVALID_FORMAT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, list } from "vael:linux/mounts";
   *
   * if (isAvailable()) {
   *   console.log((await list()).map((m) => m.mountPoint));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function list(): Promise<readonly MountInfo[]>;

  /**
   * Synchronously read and parse `/proc/self/mountinfo`.
   *
   * @returns Frozen array of `MountInfo` entries.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"` (exceeds `8 MiB` or `16_384` entries),
   *   `"VAEL_LINUX_INVALID_FORMAT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSync } from "vael:linux/mounts";
   *
   * if (isAvailable()) {
   *   console.log(listSync().length);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSync(): readonly MountInfo[];

  /**
   * Asynchronously resolve the mount entry containing `path` (longest matching
   * mount point prefix after canonicalizing `path`).
   *
   * @param path Filesystem path to resolve.
   * @returns Promise resolving to the matching `MountInfo`, or `null`.
   * @throws {TypeError} when `path` is not a string or contains NUL bytes.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (empty path), `"VAEL_LINUX_NOT_FOUND"`
   *   (missing path or mountinfo), `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_INVALID_FORMAT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { findMount, isAvailable } from "vael:linux/mounts";
   *
   * if (isAvailable()) {
   *   console.log((await findMount("/"))?.fsType);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function findMount(path: string): Promise<MountInfo | null>;

  /**
   * Synchronously resolve the mount entry containing `path`.
   *
   * @param path Filesystem path to resolve.
   * @returns Matching `MountInfo`, or `null`.
   * @throws {TypeError} when `path` is not a string or contains NUL bytes.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (empty path), `"VAEL_LINUX_NOT_FOUND"`
   *   (missing path or mountinfo), `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_INVALID_FORMAT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { findMountSync, isAvailable } from "vael:linux/mounts";
   *
   * if (isAvailable()) {
   *   console.log(findMountSync("/")?.mountPoint);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function findMountSync(path: string): MountInfo | null;

  /**
   * Pure bounded parser for `/proc/self/mountinfo` text (runs on all
   * platforms).
   *
   * @param text Raw `/proc/self/mountinfo` text.
   * @returns Frozen array of `MountInfo` records.
   * @throws {TypeError} when `text` is not a string.
   * @throws {Error} with `.code` `"VAEL_LINUX_INVALID_FORMAT"` (malformed line
   *   or empty mount point) or `"VAEL_LINUX_LIMIT_EXCEEDED"` (exceeds `8 MiB`
   *   or `16_384` entries).
   *
   * @example
   * ```ts
   * import { parseMountinfo } from "vael:linux/mounts";
   *
   * const mounts = parseMountinfo(
   *   "30 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw\n",
   * );
   * console.log(mounts[0].fsType, mounts[0].mountPoint);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseMountinfo(text: string): readonly MountInfo[];
}
