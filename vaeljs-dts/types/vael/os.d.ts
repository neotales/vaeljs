/**
 * Pure compile-time operating system target constants.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes,
 * including `virtual-fs` and `wasm32` playgrounds. Exposes normalized target
 * identifiers (`platform`, `arch`), boolean target predicates (`WINDOWS`,
 * `LINUX`, `DARWIN`, `FREEBSD`, `UNIX`), and platform convention strings
 * (`EOL`, `PATH_SEP`, `DIR_SEP`, `DEV_NULL`, `EXE_EXT`). Performs no runtime
 * host probe and installs no globals.
 *
 * For live host OS release probing, see `vael:os/release`. For user and group
 * queries, see `vael:os/user`. For standard directories, see `vael:os/dirs`.
 *
 * @example
 * ```ts
 * import { arch, DIR_SEP, EOL, platform, WINDOWS } from "vael:os";
 *
 * console.log(`Target: ${platform}/${arch} windows=${WINDOWS} sep=${DIR_SEP}`);
 * console.log(`Line ending length: ${EOL.length}`);
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:os" {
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
   * `true` when compiled for Windows (`platform === "windows"`).
   *
   * @example
   * ```ts
   * import { WINDOWS } from "vael:os";
   *
   * console.log(WINDOWS);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const WINDOWS: boolean;

  /**
   * `true` when compiled for Linux (`platform === "linux"`).
   *
   * @example
   * ```ts
   * import { LINUX } from "vael:os";
   *
   * console.log(LINUX);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const LINUX: boolean;

  /**
   * `true` when compiled for macOS / Darwin (`platform === "darwin"`).
   *
   * @example
   * ```ts
   * import { DARWIN } from "vael:os";
   *
   * console.log(DARWIN);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const DARWIN: boolean;

  /**
   * `true` when compiled for FreeBSD (`platform === "freebsd"`).
   *
   * @example
   * ```ts
   * import { FREEBSD } from "vael:os";
   *
   * console.log(FREEBSD);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const FREEBSD: boolean;

  /**
   * `true` when compiled for a Unix-family operating system.
   *
   * @example
   * ```ts
   * import { UNIX } from "vael:os";
   *
   * console.log(UNIX);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const UNIX: boolean;

  /**
   * Platform end-of-line sequence (`"\r\n"` on Windows, `"\n"` elsewhere).
   *
   * @example
   * ```ts
   * import { EOL } from "vael:os";
   *
   * const lines = ["a", "b"].join(EOL);
   * console.log(lines);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const EOL: "\r\n" | "\n";

  /**
   * Platform `PATH` environment variable list separator (`";"` on Windows,
   * `":"` elsewhere).
   *
   * @example
   * ```ts
   * import { PATH_SEP } from "vael:os";
   *
   * const joined = ["/usr/local/bin", "/usr/bin"].join(PATH_SEP);
   * console.log(joined);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const PATH_SEP: ";" | ":";

  /**
   * Platform filesystem directory separator (`"\\"` on Windows, `"/"`
   * elsewhere).
   *
   * @example
   * ```ts
   * import { DIR_SEP } from "vael:os";
   *
   * console.log(`a${DIR_SEP}b`);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const DIR_SEP: "\\" | "/";

  /**
   * Platform null device path (`"\\\\.\\nul"` on Windows, `"/dev/null"`
   * elsewhere).
   *
   * @example
   * ```ts
   * import { DEV_NULL } from "vael:os";
   *
   * console.log(DEV_NULL);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const DEV_NULL: "\\\\.\\nul" | "/dev/null";

  /**
   * Platform executable filename extension (`".exe"` on Windows, `""`
   * elsewhere).
   *
   * @example
   * ```ts
   * import { EXE_EXT } from "vael:os";
   *
   * console.log(`mytool${EXE_EXT}`);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export const EXE_EXT: ".exe" | "";
}
