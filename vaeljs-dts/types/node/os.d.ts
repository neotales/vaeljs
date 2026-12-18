/**
 * Node-compatible operating system metadata utilities.
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { arch, cpus, homedir, hostname, platform, tmpdir } from "node:os";
 *
 * console.log(platform(), arch(), cpus().length);
 * console.log(hostname(), homedir(), tmpdir());
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:os" {
  import { Buffer } from "node:buffer";

  /**
   * CPU core descriptor returned in the array from `cpus()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface CpuInfo {
    /**
     * CPU model string reported by the host (`"unknown"` only when the
     * platform cannot report one).
     *
     * @since 0.0.0-alpha.0
     */
    model: string;
    /**
     * CPU clock speed in MHz as reported by the host (`0` when unavailable).
     *
     * @since 0.0.0-alpha.0
     */
    speed: number;
    /**
     * Cumulative CPU time breakdown in milliseconds since boot, from host
     * enumeration (never CPU affinity).
     *
     * @since 0.0.0-alpha.0
     */
    times: {
      /**
       * Milliseconds spent in user mode.
       *
       * @since 0.0.0-alpha.0
       */
      user: number;
      /**
       * Milliseconds spent in nice mode.
       *
       * @since 0.0.0-alpha.0
       */
      nice: number;
      /**
       * Milliseconds spent in system (kernel) mode.
       *
       * @since 0.0.0-alpha.0
       */
      sys: number;
      /**
       * Milliseconds spent in idle mode.
       *
       * @since 0.0.0-alpha.0
       */
      idle: number;
      /**
       * Milliseconds spent servicing hardware interrupts.
       *
       * @since 0.0.0-alpha.0
       */
      irq: number;
    };
  }

  /**
   * Return the operating system platform identifier.
   *
   * @returns Node-compatible platform string such as `"linux"`, `"darwin"`, or `"win32"`.
   * @example
   * ```ts
   * import { platform } from "node:os";
   *
   * console.log(platform());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function platform(): string;
  /**
   * Return the operating system CPU architecture identifier.
   *
   * @returns Node-compatible architecture string such as `"x64"` or `"arm64"`.
   * @example
   * ```ts
   * import { arch } from "node:os";
   *
   * console.log(arch());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function arch(): string;
  /**
   * Operating system end-of-line marker (`"\n"` or `"\r\n"`).
   *
   * @since 0.0.0-alpha.0
   */
  export const EOL: "\n" | "\r\n";
  /**
   * Return the current user's home directory path.
   *
   * @returns Path string of the current user's home directory. An
   * explicitly empty `HOME` returns `""`; an unset `HOME` falls back to
   * the passwd entry. Non-UTF-8 bytes are decoded lossily.
   * @example
   * ```ts
   * import { homedir } from "node:os";
   *
   * console.log(homedir());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function homedir(): string;
  /**
   * Return the operating system's default directory for temporary files.
   *
   * @returns Path string of the system temporary directory, following
   * `TMPDIR` → `TMP` → `TEMP` (empty values skipped) with a single
   * trailing separator removed. Non-UTF-8 bytes are decoded lossily.
   * @example
   * ```ts
   * import { tmpdir } from "node:os";
   *
   * console.log(tmpdir());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function tmpdir(): string;
  /**
   * Return the host name of the operating system.
   *
   * @returns Hostname string of the machine from the kernel hostname
   * query (never the spoofable `HOSTNAME` environment variable).
   * @example
   * ```ts
   * import { hostname } from "node:os";
   *
   * console.log(hostname());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function hostname(): string;
  /**
   * Return an array of objects containing information about each logical CPU core.
   *
   * @returns Array of `CpuInfo` descriptors matching the host logical CPU count.
   * @example
   * ```ts
   * import { cpus } from "node:os";
   *
   * console.log(`Logical cores: ${cpus().length}`);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function cpus(): CpuInfo[];
  /**
   * Return the CPU endianness (`"BE"` or `"LE"`).
   *
   * @returns `"BE"` for big-endian or `"LE"` for little-endian architectures.
   * @example
   * ```ts
   * import { endianness } from "node:os";
   *
   * console.log(endianness());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function endianness(): "BE" | "LE";
  /**
   * Return the operating system name.
   *
   * @returns OS name such as `"Linux"`, `"Darwin"`, or `"Windows_NT"`.
   * @example
   * ```ts
   * import { type } from "node:os";
   *
   * console.log(type());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function type(): string;
  /**
   * Operating system constants exposed on `os.constants`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface OsConstants {
    /** POSIX/platform signal numbers (`SIGINT`, `SIGTERM`, etc.). @since 0.0.0-alpha.2 */
    readonly signals: Readonly<Record<string, number>>;
    /** POSIX/platform `errno` error codes (`ENOENT`, `EACCES`, etc.); mutable like Node. @since 0.0.0-alpha.2 */
    errno: Record<string, number>;
    /** Process scheduling priority constants (`PRIORITY_LOW`, `PRIORITY_NORMAL`, etc.); mutable like Node. @since 0.0.0-alpha.2 */
    priority: Record<string, number>;
    /** Dynamic linker flags (`RTLD_LAZY`, `RTLD_NOW`, etc.); mutable like Node. Empty on Windows. @since 0.0.0-alpha.2 */
    dlopen: Record<string, number>;
    /** Socket address reuse constant (`UV_UDP_REUSEADDR`). @since 0.0.0-alpha.2 */
    readonly UV_UDP_REUSEADDR: number;
  }

  /**
   * Return the machine type string.
   *
   * @returns Machine hardware identifier such as `"x86_64"` or `"arm64"`.
   * @example
   * ```ts
   * import { machine } from "node:os";
   *
   * console.log(machine());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function machine(): string;
  /**
   * Return an estimate of the default amount of parallelism a program should use.
   *
   * @returns Positive integer count of available parallel execution units.
   * @example
   * ```ts
   * import { availableParallelism } from "node:os";
   *
   * console.log(availableParallelism());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function availableParallelism(): number;
  /**
   * Return the operating system release string.
   *
   * @returns OS release version string (for example `"6.8.0"` or `"23.4.0"`).
   * @example
   * ```ts
   * import { release } from "node:os";
   *
   * console.log(release());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function release(): string;
  /**
   * Platform-specific path to the null device (`"/dev/null"` on POSIX, `"\\\\.\\nul"` on Windows).
   *
   * @since 0.0.0-alpha.2
   */
  export const devNull: "/dev/null" | "\\\\.\\nul";
  /**
   * Operating system signal, errno, priority, and dlopen constants.
   *
   * @since 0.0.0-alpha.2
   */
  export const constants: OsConstants;

  /**
   * User identity returned by {@link userInfo}.
   *
   * On `vjs` and `vjs-lite` native targets this is the real process user.
   * `wasm32` throws instead of returning this object.
   *
   * `T` is `string` by default and `Buffer` when `encoding` is `"buffer"`.
   *
   * @since 0.0.0-alpha.12
   */
  export interface UserInfo<T extends string | Buffer = string> {
    /** Numeric uid, or `-1` when the platform has none. @since 0.0.0-alpha.12 */
    uid: number;
    /** Numeric gid, or `-1` when the platform has none. @since 0.0.0-alpha.12 */
    gid: number;
    /** Account name. @since 0.0.0-alpha.12 */
    username: T;
    /** Home directory. @since 0.0.0-alpha.12 */
    homedir: T;
    /** Login shell, or `null` when unavailable. @since 0.0.0-alpha.12 */
    shell: T | null;
  }

  /**
   * Encoding selector for {@link userInfo}.
   *
   * @since 0.0.0-alpha.12
   */
  export interface UserInfoOptions {
    /**
     * Any `Buffer` encoding: `"buffer"` returns `Buffer`s; every other
     * supported encoding decodes the string fields with it (Node.js
     * semantics). Unknown encodings throw `ERR_UNKNOWN_ENCODING`.
     * @since 0.0.0-alpha.12
     */
    encoding?: string;
  }

  /**
   * One address record from {@link networkInterfaces}.
   *
   * @since 0.0.0-alpha.12
   */
  export interface NetworkInterfaceInfo {
    /** IP address string. @since 0.0.0-alpha.12 */
    address: string;
    /** Subnet mask string. @since 0.0.0-alpha.12 */
    netmask: string;
    /** `"IPv4"` or `"IPv6"`. @since 0.0.0-alpha.12 */
    family: "IPv4" | "IPv6";
    /** Lowercase MAC address. @since 0.0.0-alpha.12 */
    mac: string;
    /** `true` for loopback interfaces. @since 0.0.0-alpha.12 */
    internal: boolean;
    /** CIDR notation, or `null` when unavailable. @since 0.0.0-alpha.12 */
    cidr: string | null;
    /** IPv6 scope id. Absent for IPv4. @since 0.0.0-alpha.12 */
    scopeid?: number;
  }

  /**
   * Return the current user's uid, gid, username, home directory, and shell.
   *
   * Available in both `vjs` and `vjs-lite` on Linux, macOS, and Windows.
   * `wasm32` throws `ERR_UNSUPPORTED`.
   *
   * @returns User identity with string fields.
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` on `wasm32` or when the host cannot identify the user.
   * @example
   * ```ts
   * import { userInfo } from "node:os";
   *
   * const user = userInfo();
   * console.log(user.username, user.homedir);
   * const buffered = userInfo({ encoding: "buffer" });
   * console.log(buffered.username.length);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function userInfo(): UserInfo<string>;
  /**
   * Return string user fields. Omitted `encoding` defaults to `"utf8"`.
   *
   * @param options Encoding selector. `"utf8"` and omitted both return strings.
   * @returns User identity with string fields. Non-object `options`
   * values are treated as defaults, matching Node.js.
   * @example
   * ```ts
   * import { userInfo } from "node:os";
   *
   * console.log(userInfo({ encoding: "utf8" }).username);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function userInfo(options: { encoding?: "utf8" }): UserInfo<string>;
  /**
   * Return `Buffer` user fields.
   *
   * @param options Encoding selector with `encoding` set to `"buffer"`.
   * @returns User identity whose string fields are `Buffer`s.
   * @example
   * ```ts
   * import { userInfo } from "node:os";
   *
   * console.log(userInfo({ encoding: "buffer" }).homedir.length);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function userInfo(options: { encoding: "buffer" }): UserInfo<Buffer>;
  /**
   * Return user fields as strings or `Buffer`s depending on `encoding`.
   *
   * @param options Optional encoding selector. Non-object values are
   * treated as defaults, matching Node.js.
   * @returns User identity. String fields are `Buffer`s when `encoding` is `"buffer"`.
   * @throws {TypeError} with `code = "ERR_UNKNOWN_ENCODING"` when `encoding` is unsupported.
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` on `wasm32` or when the host cannot identify the user.
   * @example
   * ```ts
   * import { userInfo } from "node:os";
   *
   * const user = userInfo({ encoding: "utf8" });
   * console.log(user.uid, user.gid);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function userInfo(options?: UserInfoOptions): UserInfo<string | Buffer>;

  /**
   * Return a map of network interface name to address records.
   *
   * Available in both `vjs` and `vjs-lite` on Linux, macOS, and Windows.
   * `wasm32` throws `ERR_UNSUPPORTED`.
   *
   * @returns Interface name to address list as a plain object in host
   * enumeration order.
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` on `wasm32` or when enumeration fails.
   * @example
   * ```ts
   * import { networkInterfaces } from "node:os";
   *
   * const ifaces = networkInterfaces();
   * const first = Object.values(ifaces)[0];
   * console.log(first?.[0]?.address);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function networkInterfaces(): Record<string, NetworkInterfaceInfo[]>;

  /**
   * Return total physical memory in bytes.
   *
   * @example
   * ```ts
   * import { totalmem } from "node:os";
   * console.log(totalmem());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function totalmem(): number;
  /**
   * Return free physical memory in bytes.
   *
   * @example
   * ```ts
   * import { freemem } from "node:os";
   * console.log(freemem());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function freemem(): number;
  /**
   * Return system uptime in seconds.
   *
   * @example
   * ```ts
   * import { uptime } from "node:os";
   * console.log(uptime());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function uptime(): number;
  /**
   * Return the 1-, 5-, and 15-minute load averages.
   *
   * @example
   * ```ts
   * import { loadavg } from "node:os";
   * console.log(loadavg());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function loadavg(): number[];
  /**
   * Return the operating system kernel version string.
   *
   * @example
   * ```ts
   * import { version } from "node:os";
   * console.log(version());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function version(): string;
  /**
   * Return the scheduling priority of `pid` (`0` = current process).
   *
   * @param pid Optional process identifier (defaults to the current process).
   * @returns Priority in `[-20, 19]`.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` for non-numeric `pid`.
   * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` for non-integer or out-of-range `pid`.
   * @throws {Error} with `code = "ERR_SYSTEM_ERROR"` for OS failures such as `ESRCH`.
   * @example
   * ```ts
   * import { getPriority } from "node:os";
   * console.log(getPriority());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function getPriority(pid?: number): number;
  /**
   * Set the scheduling priority of a process.
   *
   * Accepts `setPriority(priority)` for the current process or
   * `setPriority(pid, priority)`. `priority` must be an integer in
   * `[-20, 19]` (see `constants.priority`).
   *
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` for non-numeric arguments.
   * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` for out-of-range values.
   * @throws {Error} with `code = "ERR_SYSTEM_ERROR"` for OS failures such as `ESRCH`/`EPERM`.
   * @example
   * ```ts
   * import { setPriority } from "node:os";
   * setPriority(0);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function setPriority(priority: number): void;
  export function setPriority(pid: number, priority: number): void;

  /**
   * Default export mirroring `node:os` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** Return the operating system platform identifier. @since 0.0.0-alpha.0 */
    platform: typeof platform;
    /** Return the operating system CPU architecture identifier. @since 0.0.0-alpha.0 */
    arch: typeof arch;
    /** Operating system end-of-line marker (`"\n"` or `"\r\n"`). @since 0.0.0-alpha.0 */
    EOL: typeof EOL;
    /** Return the current user's home directory path. @since 0.0.0-alpha.0 */
    homedir: typeof homedir;
    /** Return the system temporary directory path. @since 0.0.0-alpha.0 */
    tmpdir: typeof tmpdir;
    /** Return the operating system host name. @since 0.0.0-alpha.0 */
    hostname: typeof hostname;
    /** Return an array of logical CPU core descriptors. @since 0.0.0-alpha.0 */
    cpus: typeof cpus;
    /** Return the CPU endianness (`"BE"` or `"LE"`). @since 0.0.0-alpha.0 */
    endianness: typeof endianness;
    /** Return the operating system name. @since 0.0.0-alpha.0 */
    type: typeof type;
    /** Return the machine hardware type string. @since 0.0.0-alpha.0 */
    machine: typeof machine;
    /** Return estimated default parallelism count. @since 0.0.0-alpha.2 */
    availableParallelism: typeof availableParallelism;
    /** Return the operating system release string. @since 0.0.0-alpha.2 */
    release: typeof release;
    /** Platform-specific path to the null device. @since 0.0.0-alpha.2 */
    readonly devNull: typeof devNull;
    /** Operating system constants. @since 0.0.0-alpha.2 */
    readonly constants: OsConstants;
    /** Return the current user identity. @since 0.0.0-alpha.12 */
    userInfo: typeof userInfo;
    /** Return network interface addresses. @since 0.0.0-alpha.12 */
    networkInterfaces: typeof networkInterfaces;
    /** Return total physical memory in bytes. @since 0.0.0-alpha.24 */
    totalmem: typeof totalmem;
    /** Return free physical memory in bytes. @since 0.0.0-alpha.24 */
    freemem: typeof freemem;
    /** Return system uptime in seconds. @since 0.0.0-alpha.24 */
    uptime: typeof uptime;
    /** Return the 1-, 5-, and 15-minute load averages. @since 0.0.0-alpha.24 */
    loadavg: typeof loadavg;
    /** Return the operating system kernel version string. @since 0.0.0-alpha.24 */
    version: typeof version;
    /** Return the scheduling priority of a process. @since 0.0.0-alpha.24 */
    getPriority: typeof getPriority;
    /** Set the scheduling priority of a process. @since 0.0.0-alpha.24 */
    setPriority: typeof setPriority;
  };
  /**
   * Default export object providing all `node:os` functions and `EOL`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
