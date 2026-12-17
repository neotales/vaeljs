/**
 * FreeBSD `rc.d` (`service(8)`) and `sysrc(8)` service management.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on FreeBSD hosts. The whole specifier is native-only (including the
 * pure parsers): it is not registered on `wasm32` or in Lite
 * `--virtual-fs` mode. For portable service code, prefer the
 * cross-platform `vael:os/service` facade, which is backed by this
 * module on FreeBSD.
 *
 * Byte caps: service names 128 bytes, rcvar keys 128 bytes, rcvar
 * values 1024 bytes (values over the cap reject with
 * `"VAEL_FREEBSD_INVALID_INPUT"`). Identifiers are validated only
 * on input: `list()` returns raw `service -l` names unfiltered, so
 * a listed name outside `[A-Za-z0-9_-]` may be rejected by
 * `status()`/`start()` etc. On non-FreeBSD hosts, `isAvailable()`
 * returns `false` and OS-bound operations reject/throw with
 * `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. Installs no globals.
 *
 * @example
 * ```ts
 * import { isAvailable, list, rcvar, status } from "vael:freebsd/rc";
 *
 * if (isAvailable()) {
 *   console.log(await list());
 *   console.log(await status("sshd"));
 *   console.log(await rcvar("sshd"));
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:freebsd/rc" {
  /**
   * Runtime status returned by `status` / `statusSync` / `parseServiceStatus`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface RcServiceStatus {
    /**
     * Service name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly service: string;

    /**
     * `true` when `service <name> status` exited `0`. A broken
     * `status` verb or config error also exits non-zero; check
     * `exitCode` to distinguish a clean stop from a failed probe.
     *
     * @since 0.0.0-alpha.8
     */
    readonly running: boolean;

    /**
     * Exit code of the status invocation, or `null` when terminated
     * by a signal.
     *
     * @since 0.0.0-alpha.8
     */
    readonly exitCode: number | null;

    /**
     * Parsed numeric PID when reported (`"is running as pid <N>."`), or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly pid: number | null;

    /**
     * Combined command output.
     *
     * @since 0.0.0-alpha.8
     */
    readonly output: string;
  }

  /**
   * Variable entry parsed from `service <name> rcvar`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface RcVarEntry {
    /**
     * Variable name (for example `"sshd_enable"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Effective value (for example `"YES"` or `"NO"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly value: string;

    /**
     * Default value from `# (default: "...")`, or `null` when omitted.
     *
     * @since 0.0.0-alpha.8
     */
    readonly defaultValue: string | null;
  }

  /**
   * Options for `rc` action verbs (`start`/`stop`/`restart`/`reload`/
   * `enable`/`disable` and their `*Sync` twins).
   *
   * On timeout the child group is SIGKILLed, which can leave
   * the service in an indeterminate state; re-check with `status()`
   * afterwards. `signal` is honored before dispatch and WHILE the
   * command waits in the admission queue (aborting then cancels the
   * queued waiter and the child is never spawned); a running
   * subprocess cannot be cancelled mid-flight. Aborts reject with
   * `.code` `"AbortError"`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface RcOptions {
    /**
     * Deadline in milliseconds (default 30000). `0` does NOT disable
     * the deadline: it applies the bounded maximum ceiling of
     * 24 hours (86_400_000 ms), matching `vaeljs-std` and both
     * runtimes exactly. Queueing for an admission slot counts
     * against this deadline.
     *
     * @since 0.0.0-alpha.8
     */
    timeoutMs?: number;

    /**
     * Caller `AbortSignal`; honored before dispatch and while the
     * command waits in the admission queue. Once the subprocess is
     * running it cannot be cancelled mid-flight.
     *
     * @since 0.0.0-alpha.8
     */
    signal?: AbortSignal;
  }

  /**
   * Return `true` when FreeBSD `rc.d` (`service` / `sysrc`) is available on
   * this host.
   *
   * @returns `true` on FreeBSD hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:freebsd/rc";
   *
   * console.log(isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously list available `rc.d` services (`service -l`).
   *
   * @returns Promise resolving to an array of service names.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"`, `"VAEL_FREEBSD_COMMAND_FAILED"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, list } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   console.log(await list());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function list(): Promise<readonly string[]>;

  /**
   * Synchronously list available `rc.d` services (`service -l`).
   *
   * @returns Frozen array of service names.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"`, `"VAEL_FREEBSD_COMMAND_FAILED"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSync } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   console.log(listSync());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSync(): readonly string[];

  /**
   * Asynchronously check runtime status of `service` (`service <name> status`).
   *
   * @param service Validated `[A-Za-z0-9_-]+` service name.
   * @returns Promise resolving to `RcServiceStatus`.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"`, `"VAEL_FREEBSD_COMMAND_FAILED"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, status } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   console.log((await status("sshd")).running);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function status(service: string): Promise<RcServiceStatus>;

  /**
   * Synchronously check runtime status of `service` (`service <name> status`).
   *
   * @param service Validated `[A-Za-z0-9_-]+` service name.
   * @returns `RcServiceStatus`.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"`, `"VAEL_FREEBSD_COMMAND_FAILED"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, statusSync } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   console.log(statusSync("sshd").pid);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function statusSync(service: string): RcServiceStatus;

  /**
   * Asynchronously check whether `service` is currently running
   * (`status().running`).
   *
   * @param service Service name.
   * @returns Promise resolving to `true` if running.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isActive } from "vael:freebsd/rc";
   *
   * console.log(await isActive("sshd"));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isActive(service: string): Promise<boolean>;

  /**
   * Synchronously check whether `service` is currently running.
   *
   * @param service Service name.
   * @returns `true` if running.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isActiveSync } from "vael:freebsd/rc";
   *
   * console.log(isActiveSync("sshd"));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isActiveSync(service: string): boolean;

  /**
   * Asynchronously check whether `service` is enabled in `rc.conf`
   * (any `*_enable` rcvar equals `"YES"`).
   *
   * @param service Service name.
   * @returns Promise resolving to `true` if enabled.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isEnabled } from "vael:freebsd/rc";
   *
   * console.log(await isEnabled("sshd"));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isEnabled(service: string): Promise<boolean>;

  /**
   * Synchronously check whether `service` is enabled in `rc.conf`.
   *
   * @param service Service name.
   * @returns `true` if enabled.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isEnabledSync } from "vael:freebsd/rc";
   *
   * console.log(isEnabledSync("sshd"));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isEnabledSync(service: string): boolean;

  /**
   * Asynchronously start `service` (`service <name> start`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, start } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   await start("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function start(service: string, options?: RcOptions): Promise<void>;

  /**
   * Synchronously start `service` (`service <name> start`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, startSync } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   startSync("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function startSync(service: string, options?: RcOptions): void;

  /**
   * Asynchronously stop `service` (`service <name> stop`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, stop } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   await stop("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stop(service: string, options?: RcOptions): Promise<void>;

  /**
   * Synchronously stop `service` (`service <name> stop`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, stopSync } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   stopSync("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stopSync(service: string, options?: RcOptions): void;

  /**
   * Asynchronously restart `service` (`service <name> restart`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, restart } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   await restart("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function restart(service: string, options?: RcOptions): Promise<void>;

  /**
   * Synchronously restart `service` (`service <name> restart`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, restartSync } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   restartSync("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function restartSync(service: string, options?: RcOptions): void;

  /**
   * Asynchronously reload `service` (`service <name> reload`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, reload } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   await reload("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function reload(service: string, options?: RcOptions): Promise<void>;

  /**
   * Synchronously reload `service` (`service <name> reload`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, reloadSync } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   reloadSync("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function reloadSync(service: string, options?: RcOptions): void;

  /**
   * Asynchronously enable `service` in `rc.conf` (`service <name> enable`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { enable, isAvailable } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   await enable("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function enable(service: string, options?: RcOptions): Promise<void>;

  /**
   * Synchronously enable `service` in `rc.conf` (`service <name> enable`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { enableSync, isAvailable } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   enableSync("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function enableSync(service: string, options?: RcOptions): void;

  /**
   * Asynchronously disable `service` in `rc.conf` (`service <name> disable`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { disable, isAvailable } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   await disable("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function disable(service: string, options?: RcOptions): Promise<void>;

  /**
   * Synchronously disable `service` in `rc.conf` (`service <name> disable`).
   *
   * @param service Validated service name.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_PERMISSION_DENIED"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { disableSync, isAvailable } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   disableSync("sshd");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function disableSync(service: string, options?: RcOptions): void;

  /**
   * Asynchronously query `rc.conf` variables for `service`
   * (`service <name> rcvar`).
   *
   * @param service Validated service name.
   * @returns Promise resolving to an array of `RcVarEntry` records.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"`, `"VAEL_FREEBSD_COMMAND_FAILED"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, rcvar } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   console.log(await rcvar("sshd"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function rcvar(service: string): Promise<readonly RcVarEntry[]>;

  /**
   * Synchronously query `rc.conf` variables for `service`
   * (`service <name> rcvar`).
   *
   * @param service Validated service name.
   * @returns Frozen array of `RcVarEntry` records.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_NOT_FOUND"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"`, `"VAEL_FREEBSD_COMMAND_FAILED"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, rcvarSync } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   console.log(rcvarSync("sshd"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function rcvarSync(service: string): readonly RcVarEntry[];

  /**
   * Asynchronously read an `rc.conf` variable via `sysrc -n <key>`.
   *
   * @param key Validated `[A-Za-z0-9_]+` variable name.
   * @returns Promise resolving to the configured value, or `null` if unset.
   * @throws {TypeError} when `key` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSysrc, isAvailable } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   console.log(await getSysrc("sshd_enable"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSysrc(key: string): Promise<string | null>;

  /**
   * Synchronously read an `rc.conf` variable via `sysrc -n <key>`.
   *
   * @param key Validated `[A-Za-z0-9_]+` variable name.
   * @returns Configured value, or `null` if unset.
   * @throws {TypeError} when `key` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`, or
   *   `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSysrcSync, isAvailable } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   console.log(getSysrcSync("sshd_enable"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSysrcSync(key: string): string | null;

  /**
   * Asynchronously set an `rc.conf` variable via `sysrc <key>=<value>`.
   *
   * @param key Validated `[A-Za-z0-9_]+` variable name.
   * @param value Variable value without control characters.
   * @throws {TypeError} when `key` or `value` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_PERMISSION_DENIED"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"`, `"VAEL_FREEBSD_COMMAND_FAILED"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, setSysrc } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   await setSysrc("sshd_enable", "YES");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function setSysrc(key: string, value: string): Promise<void>;

  /**
   * Synchronously set an `rc.conf` variable via `sysrc <key>=<value>`.
   *
   * @param key Validated `[A-Za-z0-9_]+` variable name.
   * @param value Variable value without control characters.
   * @throws {TypeError} when `key` or `value` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_PERMISSION_DENIED"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"`, `"VAEL_FREEBSD_COMMAND_FAILED"`,
   *   `"VAEL_FREEBSD_TIMEOUT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, setSysrcSync } from "vael:freebsd/rc";
   *
   * if (isAvailable()) {
   *   setSysrcSync("sshd_enable", "YES");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function setSysrcSync(key: string, value: string): void;

  /**
   * Pure parser for `service -l` output.
   *
   * @param text Raw `service -l` stdout text (at most `4 MiB`).
   * @returns Frozen array of service names.
   * @throws {TypeError} when `text` is not a string.
   * @throws {Error} with `.code` `"VAEL_FREEBSD_LIMIT_EXCEEDED"`
   *   (input exceeds `4 MiB`).
   *
   * @example
   * ```ts
   * import { parseServiceList } from "vael:freebsd/rc";
   *
   * console.log(parseServiceList("sshd\npf\n"));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseServiceList(text: string): readonly string[];

  /**
   * Pure parser for `service <name> status` output and exit code.
   * Text arguments are capped at `4 MiB`
   * (`"VAEL_FREEBSD_LIMIT_EXCEEDED"`).
   *
   * @param service Service name.
   * @param exitCode Process exit code.
   * @param stdout Standard output text.
   * @param stderr Standard error text.
   * @returns Parsed `RcServiceStatus` record.
   * @throws {TypeError} when `service`, `stdout`, or `stderr` is not a string,
   *   or `exitCode` is not a number.
   * @throws {RangeError} when `exitCode` is non-integer, non-finite, or outside
   *   signed 32-bit integer bounds.
   *
   * @example
   * ```ts
   * import { parseServiceStatus } from "vael:freebsd/rc";
   *
   * const st = parseServiceStatus("sshd", 0, "sshd is running as pid 42.\n", "");
   * console.log(st.running, st.pid);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseServiceStatus(
    service: string,
    exitCode: number,
    stdout: string,
    stderr: string,
  ): RcServiceStatus;

  /**
   * Pure parser for `service <name> rcvar` output.
   *
   * @param text Raw `service <name> rcvar` stdout text.
   * @returns Frozen array of `RcVarEntry` records.
   * @throws {TypeError} when `text` is not a string.
   * @throws {Error} with `.code` `"VAEL_FREEBSD_LIMIT_EXCEEDED"`
   *   (input exceeds `4 MiB`).
   *
   * @example
   * ```ts
   * import { parseRcvar } from "vael:freebsd/rc";
   *
   * const vars = parseRcvar('sshd_enable="YES"\n# (default: "NO")\n');
   * console.log(vars[0].name, vars[0].value, vars[0].defaultValue);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseRcvar(text: string): readonly RcVarEntry[];
}
