/**
 * Windows Service Control Manager (SCM, `advapi32.dll`) management.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). On non-Windows hosts,
 * `isAvailable()` returns `false` and SCM operations reject/throw with
 * `code: "VAEL_UNSUPPORTED_PLATFORM"`. Installs no globals.
 *
 * Naming note: this module repeats its noun (`deleteService`), unlike
 * sibling modules (`deleteTask`, `deleteKey`, `removeSecret`,
 * `env.remove`). The spellings are stable public API; see each
 * module's declarations for its verb convention.
 *
 * @example
 * ```ts
 * import { isAvailable, list, status } from "vael:win32/service";
 *
 * if (isAvailable()) {
 *   const all = await list();
 *   console.log(all.length, await status("WinRM"));
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:win32/service" {
  /**
   * Normalized Windows service runtime state (`SERVICE_STATUS_CURRENT_STATE`).
   *
   * @since 0.0.0-alpha.8
   */
  export type ServiceState =
    | "stopped"
    | "start-pending"
    | "stop-pending"
    | "running"
    | "continue-pending"
    | "pause-pending"
    | "paused"
    | "unknown";

  /**
   * Windows service startup mode (`SERVICE_*_START`).
   *
   * @since 0.0.0-alpha.8
   */
  export type ServiceStartType = "boot" | "system" | "auto" | "demand" | "disabled" | "unknown";

  /**
   * Runtime status snapshot of a Windows service.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ServiceStatus {
    /**
     * Service key name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Human-readable display name (`QueryServiceConfigW`, best
     * effort), or `null` when unavailable (e.g. in `stop()` results,
     * whose `pid` is also always `null` because `ControlService`
     * does not report one).
     *
     * @since 0.0.0-alpha.8
     */
    readonly displayName: string | null;

    /**
     * Normalized current execution state.
     *
     * @since 0.0.0-alpha.8
     */
    readonly state: ServiceState;

    /**
     * Raw Win32 `dwServiceType` bitmask.
     *
     * @since 0.0.0-alpha.8
     */
    readonly serviceType: number;

    /**
     * Raw Win32 `dwControlsAccepted` bitmask.
     *
     * @since 0.0.0-alpha.8
     */
    readonly controlsAccepted: number;

    /**
     * Win32 exit code reported by the service.
     *
     * @since 0.0.0-alpha.8
     */
    readonly win32ExitCode: number;

    /**
     * Service-specific exit code.
     *
     * @since 0.0.0-alpha.8
     */
    readonly serviceExitCode: number;

    /**
     * Pending transition checkpoint counter.
     *
     * @since 0.0.0-alpha.8
     */
    readonly checkPoint: number;

    /**
     * Estimated transition wait hint in milliseconds.
     *
     * @since 0.0.0-alpha.8
     */
    readonly waitHintMs: number;

    /**
     * Active OS PID when running, or `null` if stopped/unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly pid: number | null;
  }

  /**
   * Registered configuration metadata of a Windows service.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ServiceConfig {
    /**
     * Service key name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Human-readable display name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly displayName: string;

    /**
     * Executable path and command-line arguments (`lpBinaryPathName`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly binaryPath: string;

    /**
     * Configured startup mode.
     *
     * @since 0.0.0-alpha.8
     */
    readonly startType: ServiceStartType;

    /**
     * Error control severity (`dwErrorControl`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly errorControl: number;

    /**
     * Raw Win32 `dwServiceType` bitmask.
     *
     * @since 0.0.0-alpha.8
     */
    readonly serviceType: number;

    /**
     * Load order group name, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly loadOrderGroup: string | null;

    /**
     * Logon account name (`lpServiceStartName`), or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly account: string | null;
  }

  /**
   * Options for registering a new Windows service via `create` / `createSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface CreateServiceOptions {
    /**
     * Service key name (1..=256 characters, no slashes).
     *
     * @since 0.0.0-alpha.8
     */
    name: string;

    /**
     * Optional human-readable display name (defaults to `name`).
     *
     * @since 0.0.0-alpha.8
     */
    displayName?: string;

    /**
     * Full executable path and optional arguments for the service binary.
     *
     * @since 0.0.0-alpha.8
     */
    binaryPath: string;

    /**
     * Startup mode (default: `"demand"`).
     *
     * @since 0.0.0-alpha.8
     */
    startType?: Exclude<ServiceStartType, "unknown">;

    /**
     * Optional logon account (defaults to `LocalSystem`).
     *
     * @since 0.0.0-alpha.8
     */
    account?: string;

    /**
     * Optional password for `account` (scrubbed internally after FFI call).
     *
     * @since 0.0.0-alpha.8
     */
    password?: string;
  }

  /**
   * Return `true` when running on Windows where Service Control Manager APIs
   * are available.
   *
   * @returns `true` on Windows, `false` otherwise.
   * @example
   * ```ts
   * import { isAvailable } from "vael:win32/service";
   *
   * console.log(isAvailable());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously enumerate Win32 services registered with the local SCM.
   *
   * @returns Array of service status records.
   * @throws {TypeError} if argument types are invalid.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { list } from "vael:win32/service";
   *
   * const services = await list();
   * console.log(services.filter((s) => s.state === "running").length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function list(): Promise<readonly ServiceStatus[]>;

  /**
   * Synchronously enumerate Win32 services registered with the local SCM.
   *
   * @returns Array of service status records.
   * @throws {TypeError} if argument types are invalid.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { listSync } from "vael:win32/service";
   *
   * console.log(listSync().length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listSync(): readonly ServiceStatus[];

  /**
   * Asynchronously query the current runtime status of service `name`.
   *
   * @param name Service key name.
   * @returns Current service status.
   * @throws {TypeError} if `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { status } from "vael:win32/service";
   *
   * console.log((await status("WinRM")).state);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function status(name: string): Promise<ServiceStatus>;

  /**
   * Synchronously query the current runtime status of service `name`.
   *
   * @param name Service key name.
   * @returns Current service status.
   * @throws {TypeError} if `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { statusSync } from "vael:win32/service";
   *
   * console.log(statusSync("WinRM").pid);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function statusSync(name: string): ServiceStatus;

  /**
   * Asynchronously query the registered SCM configuration of service `name`.
   *
   * @param name Service key name.
   * @returns Service configuration descriptor.
   * @throws {TypeError} if `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { config } from "vael:win32/service";
   *
   * console.log((await config("WinRM")).startType);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function config(name: string): Promise<ServiceConfig>;

  /**
   * Synchronously query the registered SCM configuration of service `name`.
   *
   * @param name Service key name.
   * @returns Service configuration descriptor.
   * @throws {TypeError} if `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { configSync } from "vael:win32/service";
   *
   * console.log(configSync("WinRM").binaryPath);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function configSync(name: string): ServiceConfig;

  /**
   * Asynchronously start service `name` with optional arguments.
   *
   * @param name Service key name.
   * @param args Optional startup arguments passed to `StartServiceW`.
   * @throws {TypeError} if `name` or `args` is invalid.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name or arguments,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { start } from "vael:win32/service";
   *
   * await start("VaelAgent");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function start(name: string, args?: readonly string[]): Promise<void>;

  /**
   * Synchronously start service `name` with optional arguments.
   *
   * @param name Service key name.
   * @param args Optional startup arguments passed to `StartServiceW`.
   * @throws {TypeError} if `name` or `args` is invalid.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name or arguments,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { startSync } from "vael:win32/service";
   *
   * startSync("VaelAgent", ["--foreground"]);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function startSync(name: string, args?: readonly string[]): void;

  /**
   * Asynchronously send `SERVICE_CONTROL_STOP` to service `name`.
   *
   * @param name Service key name.
   * @returns Resulting service status snapshot.
   * @throws {TypeError} if `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { stop } from "vael:win32/service";
   *
   * console.log((await stop("VaelAgent")).state);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function stop(name: string): Promise<ServiceStatus>;

  /**
   * Synchronously send `SERVICE_CONTROL_STOP` to service `name`.
   *
   * @param name Service key name.
   * @returns Resulting service status snapshot.
   * @throws {TypeError} if `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { stopSync } from "vael:win32/service";
   *
   * console.log(stopSync("VaelAgent").state);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function stopSync(name: string): ServiceStatus;

  /**
   * Asynchronously stop (if running), wait for `"stopped"`, start, and wait
   * for `"running"` on service `name`.
   *
   * @param name Service key name.
   * @param timeoutMs Timeout per phase in milliseconds (default: `30000`, max `300000`).
   * @returns Running service status.
   * @throws {TypeError} if `name` or `timeoutMs` is invalid.
   * @throws {RangeError} if `timeoutMs` is negative or exceeds 300,000 ms.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist,
   *   `"VAEL_WIN32_TIMEOUT"` if a wait/restart phase times out, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { restart } from "vael:win32/service";
   *
   * await restart("VaelAgent", 15000);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function restart(name: string, timeoutMs?: number): Promise<ServiceStatus>;

  /**
   * Synchronously stop (if running), wait for `"stopped"`, start, and wait
   * for `"running"` on service `name`.
   *
   * @param name Service key name.
   * @param timeoutMs Timeout per phase in milliseconds (default: `30000`, max `300000`).
   * @returns Running service status.
   * @throws {TypeError} if `name` or `timeoutMs` is invalid.
   * @throws {RangeError} if `timeoutMs` is negative or exceeds 300,000 ms.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist,
   *   `"VAEL_WIN32_TIMEOUT"` if a wait/restart phase times out, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { restartSync } from "vael:win32/service";
   *
   * console.log(restartSync("VaelAgent").pid);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function restartSync(name: string, timeoutMs?: number): ServiceStatus;

  /**
   * Asynchronously register a new Win32 service via `CreateServiceW`.
   *
   * @param options Service registration parameters.
   * @throws {TypeError} if `options` is invalid or a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name, binary path, or start type,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` when creating an existing service, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { create } from "vael:win32/service";
   *
   * await create({
   *   name: "VaelAgent",
   *   displayName: "Vael Background Agent",
   *   binaryPath: "C:\\Program Files\\Vael\\agent.exe",
   *   startType: "auto",
   * });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function create(options: CreateServiceOptions): Promise<void>;

  /**
   * Synchronously register a new Win32 service via `CreateServiceW`.
   *
   * @param options Service registration parameters.
   * @throws {TypeError} if `options` is invalid or a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name, binary path, or start type,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` when creating an existing service, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { createSync } from "vael:win32/service";
   *
   * createSync({
   *   name: "VaelAgent",
   *   binaryPath: "C:\\Program Files\\Vael\\agent.exe",
   *   startType: "demand",
   * });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function createSync(options: CreateServiceOptions): void;

  /**
   * Asynchronously mark service `name` for deletion via `DeleteService`.
   *
   * @param name Service key name.
   * @throws {TypeError} if `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { deleteService } from "vael:win32/service";
   *
   * await deleteService("VaelAgent");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteService(name: string): Promise<void>;

  /**
   * Synchronously mark service `name` for deletion via `DeleteService`.
   *
   * @param name Service key name.
   * @throws {TypeError} if `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { deleteServiceSync } from "vael:win32/service";
   *
   * deleteServiceSync("VaelAgent");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteServiceSync(name: string): void;

  /**
   * Asynchronously update the startup mode of service `name`.
   *
   * @param name Service key name.
   * @param startType Desired startup mode (`"auto"`, `"demand"`, `"disabled"`, ...).
   * @throws {TypeError} if `name` or `startType` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name or start type,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { setStartType } from "vael:win32/service";
   *
   * await setStartType("VaelAgent", "disabled");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setStartType(
    name: string,
    startType: Exclude<ServiceStartType, "unknown">,
  ): Promise<void>;

  /**
   * Synchronously update the startup mode of service `name`.
   *
   * @param name Service key name.
   * @param startType Desired startup mode.
   * @throws {TypeError} if `name` or `startType` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name or start type,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the named service does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { setStartTypeSync } from "vael:win32/service";
   *
   * setStartTypeSync("VaelAgent", "auto");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setStartTypeSync(
    name: string,
    startType: Exclude<ServiceStartType, "unknown">,
  ): void;

  /**
   * Asynchronously wait until service `name` reaches `targetState` or
   * `timeoutMs` expires.
   *
   * @param name Service key name.
   * @param targetState Desired `ServiceState`.
   * @param timeoutMs Maximum wait duration in milliseconds (default: `30000`, max `300000`).
   * @returns Service status once `targetState` is reached.
   * @throws {TypeError} if `name` or `targetState` is invalid.
   * @throws {RangeError} if `timeoutMs` is negative or exceeds 300,000 ms.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name or target state,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM access is denied,
   *   `"VAEL_WIN32_NOT_FOUND"` if the service does not exist,
   *   `"VAEL_WIN32_TIMEOUT"` on expiration, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { waitForState } from "vael:win32/service";
   *
   * const st = await waitForState("VaelAgent", "running", 10000);
   * console.log(st.pid);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function waitForState(
    name: string,
    targetState: Exclude<ServiceState, "unknown">,
    timeoutMs?: number,
  ): Promise<ServiceStatus>;

  /**
   * Synchronously wait until service `name` reaches `targetState` or
   * `timeoutMs` expires.
   *
   * @param name Service key name.
   * @param targetState Desired `ServiceState`.
   * @param timeoutMs Maximum wait duration in milliseconds (default: `30000`, max `300000`).
   * @returns Service status once `targetState` is reached.
   * @throws {TypeError} if `name` or `targetState` is invalid.
   * @throws {RangeError} if `timeoutMs` is negative or exceeds 300,000 ms.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid service name or target state,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when SCM access is denied,
   *   `"VAEL_WIN32_NOT_FOUND"` if the service does not exist,
   *   `"VAEL_WIN32_TIMEOUT"` on expiration, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 SCM failure.
   * @example
   * ```ts
   * import { waitForStateSync } from "vael:win32/service";
   *
   * const st = waitForStateSync("VaelAgent", "stopped", 10000);
   * console.log(st.state);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function waitForStateSync(
    name: string,
    targetState: Exclude<ServiceState, "unknown">,
    timeoutMs?: number,
  ): ServiceStatus;
}
