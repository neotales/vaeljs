/**
 * Operating system target constants and host OS release metadata.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Exposes compilation-target identifiers (`platform`, `arch`) using standard
 * cross-platform target names (`"darwin"` on macOS, `"linux"`, `"windows"`,
 * `"amd64"`, `"arm64"`, `"386"`), alongside `release()` for probing host OS
 * release and edition metadata. Installs no globals.
 *
 * @example
 * ```ts
 * import { arch, platform, release } from "vael:os";
 *
 * console.log(`Running on ${platform}/${arch}`);
 * const info = release();
 * console.log(info.prettyName, info.variant);
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:os" {
  /**
   * High-level operating system role or edition classification returned in
   * `OsRelease.variant`.
   *
   * @since 0.0.0-alpha.2
   */
  export type OsVariant = "desktop" | "server" | "domain-controller" | "unknown";

  /**
   * Frozen operating system release metadata returned by `release()`.
   *
   * All string fields are always present (defaulting to `""` when unavailable
   * on the host OS).
   *
   * @since 0.0.0-alpha.2
   */
  export interface OsRelease {
    /**
     * Lowercase operating system identifier (for example `"ubuntu"`, `"fedora"`,
     * `"darwin"`, or `"windows"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly id: string;

    /**
     * Short operating system name (for example `"Ubuntu"`, `"macOS"`, or
     * `"Windows 11"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly name: string;

    /**
     * Human-readable display name (for example `"Ubuntu 24.04.1 LTS"` or
     * `"Windows 11 Pro"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly prettyName: string;

    /**
     * Full version string (for example `"24.04.1 LTS (Noble Numbat)"`, `"14.5"`,
     * or `"10.0.22631"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly version: string;

    /**
     * Short machine-comparable version identifier (for example `"24.04"`,
     * `"14.5"`, or `"11"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly versionId: string;

    /**
     * Release codename when available (for example `"noble"`, `"bookworm"`, or
     * `"Sonoma"`), or `""` when unavailable.
     *
     * @since 0.0.0-alpha.2
     */
    readonly codename: string;

    /**
     * Build identifier or kernel release fallback (for example `"rolling"`,
     * `"23F79"`, or `"22631"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly build: string;

    /**
     * Edition or variant label (for example `"Workstation Edition"`, `"Pro"`,
     * or `"Datacenter"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly edition: string;

    /**
     * High-level OS role classification (`"desktop"`, `"server"`,
     * `"domain-controller"`, or `"unknown"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly variant: OsVariant;
  }

  /**
   * Compilation-target operating system identifier.
   *
   * Uses standard cross-platform target names (`"darwin"` on macOS, `"linux"`,
   * `"windows"`, `"freebsd"`, `"netbsd"`, `"aix"`, `"solaris"`, `"illumos"`,
   * `"android"`) rather than legacy names. Constant from build time; performs
   * no runtime host probe.
   *
   * @example
   * ```ts
   * import { platform } from "vael:os";
   *
   * const sep = platform === "windows" ? "\\" : "/";
   * console.log(sep);
   * ```
   *
   * @since 0.0.0-alpha.0
   */
  export const platform:
    | "darwin"
    | "linux"
    | "windows"
    | "freebsd"
    | "netbsd"
    | "aix"
    | "solaris"
    | "illumos"
    | "android"
    | (string & {});

  /**
   * Compilation-target CPU architecture identifier.
   *
   * Uses normalized OCI/Go-style short architecture names (`"amd64"`,
   * `"arm64"`, `"386"`, `"arm"`, `"riscv64"`, `"ppc64le"`, `"ppc64"`,
   * `"s390x"`, `"loong64"`). Constant from build time; performs no runtime
   * host probe.
   *
   * @example
   * ```ts
   * import { arch } from "vael:os";
   *
   * if (arch === "amd64") {
   *   console.log("64-bit x86 target");
   * }
   * ```
   *
   * @since 0.0.0-alpha.0
   */
  export const arch:
    | "amd64"
    | "arm64"
    | "386"
    | "arm"
    | "riscv64"
    | "ppc64le"
    | "ppc64"
    | "s390x"
    | "loong64"
    | (string & {});

  /**
   * Probe the host operating system and return a frozen `OsRelease` metadata
   * object.
   *
   * Reads `/etc/os-release` (falling back to `/usr/lib/os-release`) on Linux,
   * `SystemVersion.plist` on macOS, and `RtlGetVersion` / `GetProductInfo` on
   * Windows.
   *
   * @returns Frozen `OsRelease` record describing the host operating system.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { release } from "vael:os";
   *
   * const info = release();
   * console.log(info.id, info.versionId, info.variant);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function release(): OsRelease;
}
