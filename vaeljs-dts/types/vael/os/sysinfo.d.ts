/**
 * Operating system hardware, memory, disk, load, and network interface queries.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). Installs no globals.
 *
 * @example
 * ```ts
 * import { hostname, uptime, cpus, memory, diskUsage, loadavg, networkInterfaces } from "vael:os/sysinfo";
 *
 * console.log(hostname(), uptime(), cpus().length);
 * console.log(memory().totalBytes, loadavg());
 * console.log(diskUsage(".").availableBytes, Object.keys(networkInterfaces()));
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:os/sysinfo" {
  /**
   * Frozen logical CPU descriptor returned by {@link cpus}.
   *
   * @since 0.0.0-alpha.8
   */
  export interface CpuInfo {
    /**
     * Processor model string (or `"unknown"` if unavailable).
     *
     * @since 0.0.0-alpha.8
     */
    readonly model: string;

    /**
     * Reported clock frequency in megahertz (`0` if unavailable).
     *
     * @since 0.0.0-alpha.8
     */
    readonly speedMHz: number;

    /**
     * Zero-based logical processor index.
     *
     * @since 0.0.0-alpha.8
     */
    readonly logicalIndex: number;
  }

  /**
   * Frozen physical and swap memory statistics in bytes returned by {@link memory}.
   *
   * @since 0.0.0-alpha.8
   */
  export interface MemoryInfo {
    /**
     * Total installed physical RAM in bytes.
     *
     * @since 0.0.0-alpha.8
     */
    readonly totalBytes: number;

    /**
     * Completely free physical RAM in bytes.
     *
     * @since 0.0.0-alpha.8
     */
    readonly freeBytes: number;

    /**
     * RAM available for new allocations without swapping, in bytes.
     *
     * @since 0.0.0-alpha.8
     */
    readonly availableBytes: number;

    /**
     * Used physical RAM in bytes (`totalBytes - availableBytes`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly usedBytes: number;

    /**
     * Total swap capacity in bytes (`0` if swap is absent).
     *
     * @since 0.0.0-alpha.8
     */
    readonly swapTotalBytes: number;

    /**
     * Free swap capacity in bytes.
     *
     * @since 0.0.0-alpha.8
     */
    readonly swapFreeBytes: number;
  }

  /**
   * Frozen filesystem disk capacity and free space statistics in bytes returned
   * by {@link diskUsage}.
   *
   * @since 0.0.0-alpha.8
   */
  export interface DiskUsage {
    /**
     * Path passed to {@link diskUsage}.
     *
     * @since 0.0.0-alpha.8
     */
    readonly path: string;

    /**
     * Total filesystem capacity in bytes.
     *
     * @since 0.0.0-alpha.8
     */
    readonly totalBytes: number;

    /**
     * Total free space (including privileged blocks) in bytes.
     *
     * @since 0.0.0-alpha.8
     */
    readonly freeBytes: number;

    /**
     * Free space available to unprivileged callers in bytes.
     *
     * @since 0.0.0-alpha.8
     */
    readonly availableBytes: number;

    /**
     * Used filesystem space in bytes (`totalBytes - freeBytes`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly usedBytes: number;
  }

  /**
   * Frozen network interface address descriptor returned by {@link networkInterfaces}.
   *
   * @since 0.0.0-alpha.8
   */
  export interface NetworkInterfaceInfo {
    /**
     * Formatted IPv4 or IPv6 address string.
     *
     * @since 0.0.0-alpha.8
     */
    readonly address: string;

    /**
     * Formatted subnet mask string.
     *
     * @since 0.0.0-alpha.8
     */
    readonly netmask: string;

    /**
     * Address family (`"IPv4"` or `"IPv6"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly family: "IPv4" | "IPv6";

    /**
     * Lowercase colon-separated MAC address (or `"00:00:00:00:00:00"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly mac: string;

    /**
     * `true` for loopback interfaces.
     *
     * @since 0.0.0-alpha.8
     */
    readonly internal: boolean;

    /**
     * CIDR notation (`"address/prefix"`), or `null` if unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly cidr: string | null;

    /**
     * Numeric IPv6 scope ID (present on `"IPv6"` entries).
     *
     * @since 0.0.0-alpha.8
     */
    readonly scopeId?: number;
  }

  /**
   * Return the operating system host name.
   *
   * @returns Non-empty host name string.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when the OS host name lookup fails.
   *
   * @example
   * ```ts
   * import { hostname } from "vael:os/sysinfo";
   *
   * console.log(hostname());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function hostname(): string;

  /**
   * Return system uptime in finite non-negative seconds.
   *
   * @returns System uptime in seconds.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when uptime cannot be queried.
   *
   * @example
   * ```ts
   * import { uptime } from "vael:os/sysinfo";
   *
   * console.log(uptime());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function uptime(): number;

  /**
   * Return a frozen array describing each logical CPU core on the host.
   *
   * @returns Frozen array of frozen {@link CpuInfo} records.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when CPU enumeration fails.
   *
   * @example
   * ```ts
   * import { cpus } from "vael:os/sysinfo";
   *
   * console.log(cpus().map((c) => c.model));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function cpus(): readonly CpuInfo[];

  /**
   * Return frozen physical and swap memory statistics in bytes.
   *
   * @returns Frozen {@link MemoryInfo} record.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when memory statistics cannot be queried.
   *
   * @example
   * ```ts
   * import { memory } from "vael:os/sysinfo";
   *
   * const mem = memory();
   * console.log(mem.availableBytes, mem.totalBytes);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function memory(): MemoryInfo;

  /**
   * Return frozen disk capacity and free space statistics for the filesystem
   * containing `path`.
   *
   * @param path Non-empty filesystem path without NUL bytes.
   * @returns Frozen {@link DiskUsage} record.
   * @throws {TypeError} when `path` is not a non-empty string or contains NUL bytes.
   * @throws {Error} when the OS disk query fails.
   *
   * @example
   * ```ts
   * import { diskUsage } from "vael:os/sysinfo";
   *
   * const usage = diskUsage(".");
   * console.log(usage.availableBytes, usage.totalBytes);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function diskUsage(path: string): DiskUsage;

  /**
   * Return a frozen 3-tuple of 1-, 5-, and 15-minute system load averages
   * (`[0, 0, 0]` on Windows).
   *
   * @returns Frozen `[load1, load5, load15]` tuple.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when load averages cannot be queried.
   *
   * @example
   * ```ts
   * import { loadavg } from "vael:os/sysinfo";
   *
   * const [one, five, fifteen] = loadavg();
   * console.log(one, five, fifteen);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function loadavg(): readonly [number, number, number];

  /**
   * Return a frozen null-prototype record mapping each network interface name
   * to a frozen array of {@link NetworkInterfaceInfo} entries.
   *
   * @returns Frozen map of interface names to address entries.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when network interface enumeration fails.
   *
   * @example
   * ```ts
   * import { networkInterfaces } from "vael:os/sysinfo";
   *
   * console.log(Object.keys(networkInterfaces()));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function networkInterfaces(): Record<string, readonly NetworkInterfaceInfo[]>;
}
