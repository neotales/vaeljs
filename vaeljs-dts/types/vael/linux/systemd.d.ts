/**
 * Pure-Rust systemd `sd_notify` datagram client (`$NOTIFY_SOCKET`) and
 * fail-closed argv-only `systemctl` unit management.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on Linux hosts. On non-Linux platforms, `isAvailable()` returns `false` and
 * OS-bound operations reject/throw with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`.
 * Installs no globals.
 *
 * @example
 * ```ts
 * import { isAvailable, list, ready, unitStatus } from "vael:linux/systemd";
 *
 * await ready();
 * if (isAvailable()) {
 *   const units = await list("system");
 *   console.log("Units:", units.length);
 *   console.log(await unitStatus("system", "systemd-journald.service"));
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:linux/systemd" {
  /**
   * Systemd manager scope.
   *
   * @since 0.0.0-alpha.8
   */
  export type SystemdScope = "system" | "user";

  /**
   * Unit summary row parsed from `systemctl list-units`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface SystemdUnitSummary {
    /**
     * Unit name (for example `"sshd.service"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly unit: string;

    /**
     * Load state (`"loaded"`, `"not-found"`, `"masked"`, etc.).
     *
     * @since 0.0.0-alpha.8
     */
    readonly load: string;

    /**
     * Active state (`"active"`, `"inactive"`, `"failed"`, etc.).
     *
     * @since 0.0.0-alpha.8
     */
    readonly active: string;

    /**
     * Sub-state (`"running"`, `"dead"`, `"exited"`, etc.).
     *
     * @since 0.0.0-alpha.8
     */
    readonly sub: string;

    /**
     * Human-readable unit description.
     *
     * @since 0.0.0-alpha.8
     */
    readonly description: string;
  }

  /**
   * Detailed unit status parsed from `systemctl show`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface SystemdUnitStatus {
    /**
     * Canonical unit identifier (`Id`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly id: string;

    /**
     * Load state (`LoadState`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly loadState: string;

    /**
     * Active state (`ActiveState`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly activeState: string;

    /**
     * Sub-state (`SubState`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly subState: string;

    /**
     * Unit file enablement state (`UnitFileState`), or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly unitFileState: string | null;

    /**
     * Unit description (`Description`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly description: string;

    /**
     * Main service PID (`MainPID`), or `null` when not running.
     *
     * @since 0.0.0-alpha.8
     */
    readonly mainPid: number | null;

    /**
     * Last unit result (`Result`), or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly result: string | null;

    /**
     * Frozen key/value map of all properties reported by `systemctl show`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly properties: Readonly<Record<string, string>>;
  }

  /**
   * Return `true` when systemd (`systemctl` and `/run/systemd/system`) is
   * active on this Linux host.
   *
   * @returns `true` on active systemd Linux hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:linux/systemd";
   *
   * console.log("systemd available:", isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously send an `sd_notify` state payload over `$NOTIFY_SOCKET`
   * (supporting both filesystem paths and Linux `@abstract` sockets).
   *
   * Resolves to `false` when `$NOTIFY_SOCKET` is unset, or `true` when sent.
   *
   * @param state Systemd notify key/value lines (for example `"READY=1"`).
   * @returns Promise resolving to `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when `state` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (empty/oversized `state`, NUL bytes, or
   *   invalid/oversized `$NOTIFY_SOCKET` address), `"VAEL_LINUX_NOT_FOUND"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { notify } from "vael:linux/systemd";
   *
   * const sent = await notify("READY=1\nSTATUS=Listening");
   * console.log("Notified:", sent);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function notify(state: string): Promise<boolean>;

  /**
   * Synchronously send an `sd_notify` state payload over `$NOTIFY_SOCKET`.
   *
   * @param state Systemd notify key/value lines.
   * @returns `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when `state` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (empty/oversized `state`, NUL bytes, or
   *   invalid/oversized `$NOTIFY_SOCKET` address), `"VAEL_LINUX_NOT_FOUND"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { notifySync } from "vael:linux/systemd";
   *
   * console.log(notifySync("READY=1"));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function notifySync(state: string): boolean;

  /**
   * Asynchronously send `"READY=1"` over `$NOTIFY_SOCKET`.
   *
   * @returns Promise resolving to `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (invalid or oversized `$NOTIFY_SOCKET`),
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { ready } from "vael:linux/systemd";
   *
   * await ready();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function ready(): Promise<boolean>;

  /**
   * Synchronously send `"READY=1"` over `$NOTIFY_SOCKET`.
   *
   * @returns `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (invalid or oversized `$NOTIFY_SOCKET`),
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { readySync } from "vael:linux/systemd";
   *
   * readySync();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function readySync(): boolean;

  /**
   * Asynchronously send `"RELOADING=1"` over `$NOTIFY_SOCKET`.
   *
   * @returns Promise resolving to `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (invalid or oversized `$NOTIFY_SOCKET`),
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { reloading } from "vael:linux/systemd";
   *
   * await reloading();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function reloading(): Promise<boolean>;

  /**
   * Synchronously send `"RELOADING=1"` over `$NOTIFY_SOCKET`.
   *
   * @returns `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (invalid or oversized `$NOTIFY_SOCKET`),
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { reloadingSync } from "vael:linux/systemd";
   *
   * reloadingSync();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function reloadingSync(): boolean;

  /**
   * Asynchronously send `"STOPPING=1"` over `$NOTIFY_SOCKET`.
   *
   * @returns Promise resolving to `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (invalid or oversized `$NOTIFY_SOCKET`),
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { stopping } from "vael:linux/systemd";
   *
   * await stopping();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stopping(): Promise<boolean>;

  /**
   * Synchronously send `"STOPPING=1"` over `$NOTIFY_SOCKET`.
   *
   * @returns `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (invalid or oversized `$NOTIFY_SOCKET`),
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { stoppingSync } from "vael:linux/systemd";
   *
   * stoppingSync();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stoppingSync(): boolean;

  /**
   * Asynchronously send `"STATUS=<message>"` over `$NOTIFY_SOCKET`.
   *
   * @param message Single-line status message.
   * @returns Promise resolving to `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when `message` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (newline/NUL in `message` or
   *   invalid/oversized `$NOTIFY_SOCKET`), `"VAEL_LINUX_NOT_FOUND"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { notifyStatus } from "vael:linux/systemd";
   *
   * await notifyStatus("Accepting connections");
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function notifyStatus(message: string): Promise<boolean>;

  /**
   * Synchronously send `"STATUS=<message>"` over `$NOTIFY_SOCKET`.
   *
   * @param message Single-line status message.
   * @returns `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when `message` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (newline/NUL in `message` or
   *   invalid/oversized `$NOTIFY_SOCKET`), `"VAEL_LINUX_NOT_FOUND"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { notifyStatusSync } from "vael:linux/systemd";
   *
   * notifyStatusSync("Accepting connections");
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function notifyStatusSync(message: string): boolean;

  /**
   * Asynchronously send `"WATCHDOG=1"` over `$NOTIFY_SOCKET`.
   *
   * @returns Promise resolving to `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (invalid or oversized `$NOTIFY_SOCKET`),
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { watchdog } from "vael:linux/systemd";
   *
   * await watchdog();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function watchdog(): Promise<boolean>;

  /**
   * Synchronously send `"WATCHDOG=1"` over `$NOTIFY_SOCKET`.
   *
   * @returns `true` if sent, `false` if `$NOTIFY_SOCKET` is unset.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_INVALID_INPUT"` (invalid or oversized `$NOTIFY_SOCKET`),
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { watchdogSync } from "vael:linux/systemd";
   *
   * watchdogSync();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function watchdogSync(): boolean;

  /**
   * Return the configured systemd watchdog interval in microseconds from
   * `$WATCHDOG_USEC` (verifying `$WATCHDOG_PID` when set), or `null` if not
   * configured.
   *
   * @returns Watchdog interval in microseconds, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` on non-Linux hosts.
   *
   * @example
   * ```ts
   * import { watchdogUsec } from "vael:linux/systemd";
   *
   * const usec = watchdogUsec();
   * console.log("Watchdog usec:", usec);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function watchdogUsec(): number | null;

  /**
   * Asynchronously list systemd units in `scope` (`systemctl list-units`).
   *
   * @param scope `"system"` or `"user"`.
   * @returns Promise resolving to an array of `SystemdUnitSummary` records.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_COMMAND_FAILED"`, `"VAEL_LINUX_TIMEOUT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, list } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   console.log((await list("system")).slice(0, 5));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function list(scope: SystemdScope): Promise<readonly SystemdUnitSummary[]>;

  /**
   * Synchronously list systemd units in `scope` (`systemctl list-units`).
   *
   * @param scope `"system"` or `"user"`.
   * @returns Frozen array of `SystemdUnitSummary` records.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_COMMAND_FAILED"`, `"VAEL_LINUX_TIMEOUT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSync } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   console.log(listSync("system").length);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSync(scope: SystemdScope): readonly SystemdUnitSummary[];

  /**
   * Asynchronously query detailed unit properties (`systemctl show`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @returns Promise resolving to a `SystemdUnitStatus` descriptor.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_COMMAND_FAILED"`, `"VAEL_LINUX_TIMEOUT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, unitStatus } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   console.log(await unitStatus("system", "systemd-journald.service"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function unitStatus(scope: SystemdScope, unit: string): Promise<SystemdUnitStatus>;

  /**
   * Synchronously query detailed unit properties (`systemctl show`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @returns `SystemdUnitStatus` descriptor.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_COMMAND_FAILED"`, `"VAEL_LINUX_TIMEOUT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, unitStatusSync } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   console.log(unitStatusSync("system", "systemd-journald.service").activeState);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function unitStatusSync(scope: SystemdScope, unit: string): SystemdUnitStatus;

  /**
   * Asynchronously check whether `unit` is active (`systemctl is-active`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @returns Promise resolving to `true` if active, `false` otherwise.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_TIMEOUT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isActive, isAvailable } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   console.log(await isActive("system", "systemd-journald.service"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isActive(scope: SystemdScope, unit: string): Promise<boolean>;

  /**
   * Synchronously check whether `unit` is active (`systemctl is-active`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @returns `true` if active, `false` otherwise.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_TIMEOUT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isActiveSync, isAvailable } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   console.log(isActiveSync("system", "systemd-journald.service"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isActiveSync(scope: SystemdScope, unit: string): boolean;

  /**
   * Asynchronously check whether `unit` is enabled (`systemctl is-enabled`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @returns Promise resolving to `true` if enabled, `false` otherwise.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, isEnabled } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   console.log(await isEnabled("system", "systemd-journald.service"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isEnabled(scope: SystemdScope, unit: string): Promise<boolean>;

  /**
   * Synchronously check whether `unit` is enabled (`systemctl is-enabled`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @returns `true` if enabled, `false` otherwise.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, isEnabledSync } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   console.log(isEnabledSync("system", "systemd-journald.service"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isEnabledSync(scope: SystemdScope, unit: string): boolean;

  /**
   * Asynchronously start `unit` (`systemctl start`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, start } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   await start("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function start(scope: SystemdScope, unit: string): Promise<void>;

  /**
   * Synchronously start `unit` (`systemctl start`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, startSync } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   startSync("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function startSync(scope: SystemdScope, unit: string): void;

  /**
   * Asynchronously stop `unit` (`systemctl stop`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, stop } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   await stop("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stop(scope: SystemdScope, unit: string): Promise<void>;

  /**
   * Synchronously stop `unit` (`systemctl stop`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, stopSync } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   stopSync("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stopSync(scope: SystemdScope, unit: string): void;

  /**
   * Asynchronously restart `unit` (`systemctl restart`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, restart } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   await restart("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function restart(scope: SystemdScope, unit: string): Promise<void>;

  /**
   * Synchronously restart `unit` (`systemctl restart`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, restartSync } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   restartSync("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function restartSync(scope: SystemdScope, unit: string): void;

  /**
   * Asynchronously reload `unit` (`systemctl reload`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, reload } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   await reload("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function reload(scope: SystemdScope, unit: string): Promise<void>;

  /**
   * Synchronously reload `unit` (`systemctl reload`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, reloadSync } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   reloadSync("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function reloadSync(scope: SystemdScope, unit: string): void;

  /**
   * Asynchronously enable `unit` (`systemctl enable`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { enable, isAvailable } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   await enable("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function enable(scope: SystemdScope, unit: string): Promise<void>;

  /**
   * Synchronously enable `unit` (`systemctl enable`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { enableSync, isAvailable } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   enableSync("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function enableSync(scope: SystemdScope, unit: string): void;

  /**
   * Asynchronously disable `unit` (`systemctl disable`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { disable, isAvailable } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   await disable("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function disable(scope: SystemdScope, unit: string): Promise<void>;

  /**
   * Synchronously disable `unit` (`systemctl disable`).
   *
   * @param scope `"system"` or `"user"`.
   * @param unit Validated systemd unit name.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `unit`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { disableSync, isAvailable } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   disableSync("user", "my-worker.service");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function disableSync(scope: SystemdScope, unit: string): void;

  /**
   * Asynchronously reload the systemd manager unit definitions
   * (`systemctl daemon-reload`).
   *
   * @param scope `"system"` or `"user"`.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { daemonReload, isAvailable } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   await daemonReload("user");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function daemonReload(scope: SystemdScope): Promise<void>;

  /**
   * Synchronously reload the systemd manager unit definitions
   * (`systemctl daemon-reload`).
   *
   * @param scope `"system"` or `"user"`.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"`, `"VAEL_LINUX_COMMAND_FAILED"`,
   *   `"VAEL_LINUX_TIMEOUT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { daemonReloadSync, isAvailable } from "vael:linux/systemd";
   *
   * if (isAvailable()) {
   *   daemonReloadSync("user");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function daemonReloadSync(scope: SystemdScope): void;

  /**
   * Pure parser for `systemctl show` `Key=Value` output.
   *
   * @param text Raw `systemctl show` stdout text.
   * @returns Parsed `SystemdUnitStatus` descriptor.
   * @throws {TypeError} when `text` is not a string.
   *
   * @example
   * ```ts
   * import { parseSystemctlShow } from "vael:linux/systemd";
   *
   * const st = parseSystemctlShow("Id=app.service\nActiveState=active\nMainPID=42\n");
   * console.log(st.id, st.mainPid);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseSystemctlShow(text: string): SystemdUnitStatus;

  /**
   * Pure parser for `systemctl list-units --plain --no-legend --all` output.
   *
   * @param text Raw `systemctl list-units` stdout text.
   * @returns Frozen array of `SystemdUnitSummary` records.
   * @throws {TypeError} when `text` is not a string.
   *
   * @example
   * ```ts
   * import { parseSystemctlList } from "vael:linux/systemd";
   *
   * const rows = parseSystemctlList("sshd.service loaded active running OpenSSH Daemon\n");
   * console.log(rows[0].unit, rows[0].sub);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseSystemctlList(text: string): readonly SystemdUnitSummary[];
}
