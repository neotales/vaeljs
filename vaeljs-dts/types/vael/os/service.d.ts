/**
 * Cross-platform operating system service management facade.
 *
 * Dispatches uniformly to `vael:linux/systemd` on Linux, `vael:darwin/launchd`
 * on macOS, `vael:freebsd/rc` on FreeBSD, and Windows SCM on Windows. On
 * unsupported platforms or scopes, `isAvailable()` returns `false` and
 * operations reject/throw with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. Installs
 * no globals.
 *
 * @example
 * ```ts
 * import { isAvailable, list, status } from "vael:os/service";
 *
 * if (isAvailable()) {
 *   const services = await list("system");
 *   console.log("Services:", services.length);
 *   if (services.length > 0) {
 *     console.log(await status("system", services[0].name));
 *   }
 * }
 * ```
 *
 * `*Sync` methods are capped at 2 seconds and throw `VAEL_SERVICE_TIMEOUT`.
 * A sync timeout only stops waiting: the backend service state is left
 * indeterminate, and a restart whose stop already exceeded the deadline does
 * not continue on to start the service. At most 16 synchronous helpers run at
 * once; further sync calls throw `VAEL_SERVICE_BUSY` immediately.
 * Prefer the async methods. This module is a normalizing facade over
 * `vael:linux/systemd`, `vael:darwin/launchd`, `vael:freebsd/rc`, and Windows
 * SCM; those modules keep the richer platform records and error codes.
 * `list` defaults `scope` to `"system"`. Other methods take an explicit `scope` so the
 * target is explicit. Sync methods block the caller.
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:os/service" {
  /**
   * Target service manager scope (`"system"` or `"user"`).
   *
   * @since 0.0.0-alpha.8
   */
  export type ServiceScope = "system" | "user";

  /**
   * Normalized cross-platform service lifecycle state.
   *
   * @since 0.0.0-alpha.8
   */
  export type ServiceState =
    | "active"
    | "inactive"
    | "failed"
    | "activating"
    | "deactivating"
    | "unknown";

  /**
   * Normalized service status summary.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ServiceInfo {
    /**
     * Service, unit, or launchd label name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Optional human-readable description or program path.
     *
     * @since 0.0.0-alpha.8
     */
    readonly description: string | null;

    /**
     * Normalized lifecycle state.
     *
     * @since 0.0.0-alpha.8
     */
    readonly state: ServiceState;

    /**
     * Whether the service is enabled at boot/login, or `null` when unknown.
     *
     * @since 0.0.0-alpha.8
     */
    readonly enabled: boolean | null;

    /**
     * Main service PID when running and known, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly pid: number | null;
  }

  /**
   * Return `true` when an OS service manager backend is available on this host.
   *
   * @returns `true` if supported and active, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:os/service";
   *
   * console.log("OS service manager available:", isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously list services visible in `scope`.
   *
   * @param scope `"system"` or `"user"` (defaults to `"system"`).
   * @returns Promise resolving to an array of `ServiceInfo` records.
   * @throws {TypeError} when `scope` is provided and is not `"system"` or
   *   `"user"`.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, list } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   console.log(await list("system"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function list(scope?: ServiceScope): Promise<readonly ServiceInfo[]>;

  /**
   * Synchronously list services visible in `scope`.
   *
   * @param scope `"system"` or `"user"` (defaults to `"system"`).
   * @returns Frozen array of `ServiceInfo` records.
   * @throws {TypeError} when `scope` is provided and is not `"system"` or
   *   `"user"`.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSync } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   console.log(listSync("system").length);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSync(scope?: ServiceScope): readonly ServiceInfo[];

  /**
   * Asynchronously query status for `name` in `scope`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @returns Promise resolving to `ServiceInfo`.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, status } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   console.log(await status("system", "sshd"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function status(scope: ServiceScope, name: string): Promise<ServiceInfo>;

  /**
   * Synchronously query status for `name` in `scope`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @returns `ServiceInfo`.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, statusSync } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   console.log(statusSync("system", "sshd").state);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function statusSync(scope: ServiceScope, name: string): ServiceInfo;

  /**
   * Asynchronously check whether `name` is currently running/active.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @returns Promise resolving to `true` if active, `false` otherwise.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isActive, isAvailable } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   console.log(await isActive("system", "sshd"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isActive(scope: ServiceScope, name: string): Promise<boolean>;

  /**
   * Synchronously check whether `name` is currently running/active.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @returns `true` if active, `false` otherwise.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isActiveSync, isAvailable } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   console.log(isActiveSync("system", "sshd"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isActiveSync(scope: ServiceScope, name: string): boolean;

  /**
   * Asynchronously check whether `name` is enabled for automatic startup.
   *
   * Not supported on macOS (`launchd` does not expose a direct equivalent),
   * where it rejects with `"VAEL_UNSUPPORTED_PLATFORM"`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @returns Promise resolving to `true` if enabled, `false` otherwise.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (including on
   *   macOS), `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, isEnabled } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   console.log(await isEnabled("system", "sshd"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isEnabled(scope: ServiceScope, name: string): Promise<boolean>;

  /**
   * Synchronously check whether `name` is enabled for automatic startup.
   *
   * Not supported on macOS (`launchd` does not expose a direct equivalent),
   * where it throws `"VAEL_UNSUPPORTED_PLATFORM"`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @returns `true` if enabled, `false` otherwise.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (including on
   *   macOS), `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, isEnabledSync } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   console.log(isEnabledSync("system", "sshd"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isEnabledSync(scope: ServiceScope, name: string): boolean;

  /**
   * Asynchronously start service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, start } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   await start("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function start(scope: ServiceScope, name: string): Promise<void>;

  /**
   * Synchronously start service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, startSync } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   startSync("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function startSync(scope: ServiceScope, name: string): void;

  /**
   * Asynchronously stop service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, stop } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   await stop("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stop(scope: ServiceScope, name: string): Promise<void>;

  /**
   * Synchronously stop service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, stopSync } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   stopSync("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stopSync(scope: ServiceScope, name: string): void;

  /**
   * Asynchronously restart service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, restart } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   await restart("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function restart(scope: ServiceScope, name: string): Promise<void>;

  /**
   * Synchronously restart service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, restartSync } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   restartSync("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function restartSync(scope: ServiceScope, name: string): void;

  /**
   * Asynchronously reload configuration for service `name`.
   *
   * Not supported on macOS (`launchd` has no generic reload verb) or Windows
   * (SCM has no generic reload verb), where it rejects with
   * `"VAEL_UNSUPPORTED_PLATFORM"`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (including on
   *   macOS and Windows), `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, reload } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   await reload("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function reload(scope: ServiceScope, name: string): Promise<void>;

  /**
   * Synchronously reload configuration for service `name`.
   *
   * Not supported on macOS (`launchd` has no generic reload verb) or Windows
   * (SCM has no generic reload verb), where it throws
   * `"VAEL_UNSUPPORTED_PLATFORM"`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (including on
   *   macOS and Windows), `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, reloadSync } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   reloadSync("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function reloadSync(scope: ServiceScope, name: string): void;

  /**
   * Asynchronously enable automatic startup for service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { enable, isAvailable } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   await enable("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function enable(scope: ServiceScope, name: string): Promise<void>;

  /**
   * Synchronously enable automatic startup for service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { enableSync, isAvailable } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   enableSync("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function enableSync(scope: ServiceScope, name: string): void;

  /**
   * Asynchronously disable automatic startup for service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { disable, isAvailable } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   await disable("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function disable(scope: ServiceScope, name: string): Promise<void>;

  /**
   * Synchronously disable automatic startup for service `name`.
   *
   * @param scope `"system"` or `"user"`.
   * @param name Validated service/unit/label identifier.
   * @throws {TypeError} when `scope` is not `"system"` or `"user"`, or `name`
   *   is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_SERVICE_UNAVAILABLE"`, `"VAEL_SERVICE_INVALID_INPUT"`,
   *   `"VAEL_SERVICE_NOT_FOUND"`, `"VAEL_SERVICE_PERMISSION_DENIED"`,
   *   `"VAEL_SERVICE_LIMIT_EXCEEDED"`, `"VAEL_SERVICE_COMMAND_FAILED"`,
   *   `"VAEL_SERVICE_TIMEOUT"`, or `"VAEL_SERVICE_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { disableSync, isAvailable } from "vael:os/service";
   *
   * if (isAvailable()) {
   *   disableSync("user", "my-worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function disableSync(scope: ServiceScope, name: string): void;
}
