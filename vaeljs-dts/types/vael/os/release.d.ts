/**
 * Host operating system release detection and metadata parsers.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). Reads `/etc/os-release`
 * and `/proc/sys/kernel/osrelease` on Linux, `SystemVersion.plist` (XML or
 * binary `bplist00`) + `uname` on macOS, `uname` + `/bin/freebsd-version` on
 * FreeBSD, and `RtlGetVersion` + `GetProductInfo` + Registry `CurrentVersion` +
 * `kernel32.dll` PE `VS_VERSIONINFO` on Windows. Installs no globals.
 *
 * @example
 * ```ts
 * import { parseOsRelease, release } from "vael:os/release";
 *
 * const host = release();
 * console.log(host.prettyName, host.kernelVersion, host.architecture);
 *
 * const parsed = parseOsRelease('ID=ubuntu\nID_LIKE=debian\nVERSION_ID="24.04"\n');
 * console.log(parsed.id, parsed.idLike);
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:os/release" {
  /**
   * High-level operating system role or edition classification returned in
   * `OsRelease.variant`.
   *
   * @since 0.0.0-alpha.8
   */
  export type OsVariant = "desktop" | "server" | "domain-controller" | "unknown";

  /**
   * Frozen operating system release metadata returned by `release()`,
   * `parseOsRelease()`, and `parseSystemVersionPlist()`.
   *
   * All string fields are always present (defaulting to `""` when unavailable).
   *
   * @since 0.0.0-alpha.8
   */
  export interface OsRelease {
    /**
     * Lowercase operating system identifier (for example `"ubuntu"`, `"fedora"`,
     * `"darwin"`, `"freebsd"`, or `"windows"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly id: string;

    /**
     * Closely related parent operating system identifiers parsed from `ID_LIKE`
     * (for example `["debian"]`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly idLike: readonly string[];

    /**
     * Short operating system name (for example `"Ubuntu"`, `"macOS"`,
     * `"FreeBSD"`, or `"Windows 11"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Human-readable display name (for example `"Ubuntu 24.04.1 LTS"` or
     * `"Windows 11 Pro"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly prettyName: string;

    /**
     * Full version string (for example `"24.04.1 LTS (Noble Numbat)"`, `"14.5"`,
     * or `"10.0.22631"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly version: string;

    /**
     * Short machine-comparable version identifier (for example `"24.04"`,
     * `"14.5"`, `"14.1"`, or `"11"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly versionId: string;

    /**
     * Human-readable feature release label (for example `"24H2"` on Windows,
     * or `""` when unavailable).
     *
     * @since 0.0.0-alpha.8
     */
    readonly displayVersion: string;

    /**
     * Release codename when available (for example `"noble"`, `"bookworm"`, or
     * `"Sonoma"`), or `""` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly codename: string;

    /**
     * Build identifier or kernel release fallback (for example `"rolling"`,
     * `"23F79"`, or `"22631"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly build: string;

    /**
     * Windows Update Build Revision (for example `"4317"`), or `""` on other
     * platforms.
     *
     * @since 0.0.0-alpha.8
     */
    readonly ubr: string;

    /**
     * Edition or variant label (for example `"Workstation Edition"`, `"Pro"`,
     * or `"Datacenter"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly edition: string;

    /**
     * High-level OS role classification (`"desktop"`, `"server"`,
     * `"domain-controller"`, or `"unknown"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly variant: OsVariant;

    /**
     * Host kernel release string (for example `"6.8.0-45-generic"`, `"23.5.0"`,
     * `"14.1-RELEASE"`, or `"10.0.22631.4317"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly kernelVersion: string;

    /**
     * Normalized host CPU architecture (for example `"amd64"`, `"arm64"`, or
     * `""` for offline string parses).
     *
     * @since 0.0.0-alpha.8
     */
    readonly architecture: string;
  }

  /**
   * Probe the current host operating system and return a frozen `OsRelease`
   * metadata object.
   *
   * @returns Frozen `OsRelease` record describing the host operating system.
   * @throws {TypeError} when any argument is supplied.
   *
   * @example
   * ```ts
   * import { release } from "vael:os/release";
   *
   * const info = release();
   * console.log(info.id, info.versionId, info.kernelVersion);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function release(): OsRelease;

  /**
   * Parse freedesktop `/etc/os-release` key-value content into a frozen
   * `OsRelease` object.
   *
   * @param content Raw `/etc/os-release` text.
   * @param kernelRelease Optional kernel release string used for
   *   `kernelVersion` and as a fallback for `build` when `BUILD_ID` is empty.
   * @returns Frozen `OsRelease` metadata record.
   * @throws {TypeError} when `content` is not a string or `kernelRelease` is
   *   neither `undefined` nor a string.
   * @throws {RangeError} when input exceeds bounded parser limits.
   *
   * @example
   * ```ts
   * import { parseOsRelease } from "vael:os/release";
   *
   * const info = parseOsRelease('ID=fedora\nVERSION_ID=40\n', "6.10.3");
   * console.log(info.id, info.versionId, info.kernelVersion);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseOsRelease(
    content: string,
    kernelRelease?: string,
  ): OsRelease;

  /**
   * Parse a macOS `SystemVersion.plist` payload (XML or binary `bplist00`)
   * into a frozen `OsRelease` object.
   *
   * @param content XML string or `bplist00` / UTF-8 XML `Uint8Array`.
   * @returns Frozen `OsRelease` metadata record with `id: "darwin"`.
   * @throws {TypeError} when `content` is neither a string nor an attached
   *   `Uint8Array`.
   * @throws {RangeError} when `content` exceeds bounded parser limits.
   * @throws {Error} when the plist payload is malformed.
   *
   * @example
   * ```ts
   * import { parseSystemVersionPlist } from "vael:os/release";
   *
   * const xml = '<plist version="1.0"><dict><key>ProductName</key><string>macOS</string><key>ProductVersion</key><string>15.2</string><key>ProductBuildVersion</key><string>24C101</string></dict></plist>';
   * const info = parseSystemVersionPlist(xml);
   * console.log(info.codename, info.build);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseSystemVersionPlist(
    content: string | Uint8Array,
  ): OsRelease;
}
