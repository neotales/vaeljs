/**
 * Windows Task Scheduler management and pure-Rust Task Scheduler XML builder
 * and parser.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). On non-Windows hosts,
 * `isAvailable()` returns `false` and Task Scheduler operations reject/throw
 * with `code: "VAEL_UNSUPPORTED_PLATFORM"` (except pure `buildTaskXml` and
 * `parseTaskXml`). Validates task names fail-closed against traversal (`..`)
 * and flag injection. Installs no globals.
 *
 * @example
 * ```ts
 * import { isAvailable, list, register, run } from "vael:win32/scheduler";
 *
 * if (isAvailable()) {
 *   await register({
 *     name: "\\Vael\\NightlySync",
 *     command: "C:\\Program Files\\Vael\\vjs.exe",
 *     arguments: "run C:\\scripts\\sync.ts",
 *     trigger: { kind: "daily", startBoundary: "2026-01-01T03:00:00", intervalDays: 1 },
 *   });
 *   await run("\\Vael\\NightlySync");
 *   console.log((await list()).length);
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:win32/scheduler" {
  /**
   * Discriminated schedule trigger definition for `RegisterTaskOptions`.
   *
   * @since 0.0.0-alpha.8
   */
  export type TaskTrigger =
    | {
        readonly kind: "once";
        readonly startBoundary: string;
      }
    | {
        readonly kind: "daily";
        readonly startBoundary: string;
        readonly intervalDays?: number;
      }
    | {
        readonly kind: "weekly";
        readonly startBoundary: string;
        readonly weeksInterval?: number;
      }
    | {
        readonly kind: "at-logon";
        readonly userId?: string;
      }
    | {
        readonly kind: "at-startup";
      };

  /**
   * Options for registering a scheduled task via `register` / `registerSync`
   * or generating Task Scheduler XML via `buildTaskXml`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface RegisterTaskOptions {
    /**
     * Task path/name (e.g. `"\\Vael\\NightlySync"` or `"NightlySync"`).
     *
     * @since 0.0.0-alpha.8
     */
    name: string;

    /**
     * Executable command path to run.
     *
     * @since 0.0.0-alpha.8
     */
    command: string;

    /**
     * Optional command-line arguments.
     *
     * @since 0.0.0-alpha.8
     */
    arguments?: string;

    /**
     * Optional working directory.
     *
     * @since 0.0.0-alpha.8
     */
    workingDir?: string;

    /**
     * Optional task description.
     *
     * @since 0.0.0-alpha.8
     */
    description?: string;

    /**
     * Optional task author metadata.
     *
     * @since 0.0.0-alpha.8
     */
    author?: string;

    /**
     * Optional principal account or SID (e.g. `"SYSTEM"`).
     *
     * @since 0.0.0-alpha.8
     */
    userId?: string;

    /**
     * Run with `HighestAvailable` privileges when `true` (default: `false`).
     *
     * @since 0.0.0-alpha.8
     */
    runLevelHighest?: boolean;

    /**
     * Whether the task starts enabled (default: `true`).
     *
     * @since 0.0.0-alpha.8
     */
    enabled?: boolean;

    /**
     * Schedule trigger configuration.
     *
     * @since 0.0.0-alpha.8
     */
    trigger: TaskTrigger;
  }

  /**
   * Summary record returned by `list` / `listSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ScheduledTaskSummary {
    /**
     * Canonical task path (`"\\Folder\\Task"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Next scheduled run timestamp string, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly nextRunTime: string | null;

    /**
     * Task status string (`"Ready"`, `"Running"`, `"Disabled"`, etc.), or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly status: string | null;
  }

  /**
   * Detailed scheduled task definition returned by `get` / `getSync` / `parseTaskXml`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ScheduledTaskInfo {
    /**
     * Canonical task path (`"\\Folder\\Task"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * First `<Exec><Command>` action, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly command: string | null;

    /**
     * First `<Exec><Arguments>` string, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly arguments: string | null;

    /**
     * First `<Exec><WorkingDirectory>` path, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly workingDir: string | null;

    /**
     * Task description, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly description: string | null;

    /**
     * Task author, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly author: string | null;

    /**
     * Principal user ID, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly userId: string | null;

    /**
     * Whether the task is enabled.
     *
     * @since 0.0.0-alpha.8
     */
    readonly enabled: boolean;

    /**
     * Whether `<RunLevel>` is `HighestAvailable`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly runLevelHighest: boolean;

    /**
     * Raw Task Scheduler XML payload.
     *
     * @since 0.0.0-alpha.8
     */
    readonly rawXml: string;
  }

  /**
   * Options controlling task registration overwrite behavior.
   *
   * @since 0.0.0-alpha.8
   */
  export interface RegisterOptions {
    /**
     * Replace an existing task with the same name when `true`
     * (default: `false`; overwriting requires explicit opt-in,
     * otherwise registration rejects with
     * `"VAEL_WIN32_ALREADY_EXISTS"`).
     *
     * @since 0.0.0-alpha.8
     */
    force?: boolean;
  }

  /**
   * Return `true` when running on Windows where Task Scheduler management is
   * available.
   *
   * @returns `true` on Windows, `false` otherwise.
   * @example
   * ```ts
   * import { isAvailable } from "vael:win32/scheduler";
   *
   * console.log(isAvailable());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Build a Windows Task Scheduler 1.2 XML definition from `options`. Pure and
   * available on all platforms.
   *
   * @param options Task action, principal, and trigger options.
   * @returns XML task definition string.
   * @throws {TypeError} if `options` is invalid or a `Proxy`.
   * @throws {RangeError} if `intervalDays` or `weeksInterval` is less than 1.
   * @throws {Error} with `code: "VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name, timestamp, or control characters.
   * @example
   * ```ts
   * import { buildTaskXml } from "vael:win32/scheduler";
   *
   * const xml = buildTaskXml({
   *   name: "\\Vael\\HealthCheck",
   *   command: "C:\\Program Files\\Vael\\vjs.exe",
   *   trigger: { kind: "at-startup" },
   * });
   * console.log(xml.includes("<BootTrigger>"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function buildTaskXml(options: RegisterTaskOptions): string;

  /**
   * Parse a Windows Task Scheduler XML definition into `ScheduledTaskInfo`.
   * Pure and available on all platforms.
   *
   * @param name Canonical task path/name.
   * @param xml Raw Task Scheduler XML string (up to 1 MiB).
   * @returns Parsed task definition.
   * @throws {TypeError} if `name` or `xml` is not a string.
   * @throws {Error} with `code: "VAEL_WIN32_LIMIT_EXCEEDED"` if `xml` exceeds 1 MiB or
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name or malformed XML.
   * @example
   * ```ts
   * import { buildTaskXml, parseTaskXml } from "vael:win32/scheduler";
   *
   * const xml = buildTaskXml({
   *   name: "\\Vael\\HealthCheck",
   *   command: "C:\\Program Files\\Vael\\vjs.exe",
   *   trigger: { kind: "at-startup" },
   * });
   * const info = parseTaskXml("\\Vael\\HealthCheck", xml);
   * console.log(info.command, info.enabled);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function parseTaskXml(name: string, xml: string): ScheduledTaskInfo;

  /**
   * Asynchronously list registered Windows scheduled tasks.
   *
   * @returns Array of scheduled task summaries.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { list } from "vael:win32/scheduler";
   *
   * const tasks = await list();
   * console.log(tasks.map((t) => t.name));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function list(): Promise<readonly ScheduledTaskSummary[]>;

  /**
   * Synchronously list registered Windows scheduled tasks.
   *
   * @returns Array of scheduled task summaries.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { listSync } from "vael:win32/scheduler";
   *
   * console.log(listSync().length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listSync(): readonly ScheduledTaskSummary[];

  /**
   * Asynchronously read a scheduled task definition by name.
   *
   * @param name Task path/name.
   * @returns Parsed scheduled task definition.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name or XML,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { get } from "vael:win32/scheduler";
   *
   * const task = await get("\\Vael\\NightlySync");
   * console.log(task.command, task.enabled);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function get(name: string): Promise<ScheduledTaskInfo>;

  /**
   * Synchronously read a scheduled task definition by name.
   *
   * @param name Task path/name.
   * @returns Parsed scheduled task definition.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name or XML,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { getSync } from "vael:win32/scheduler";
   *
   * console.log(getSync("\\Vael\\NightlySync").enabled);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getSync(name: string): ScheduledTaskInfo;

  /**
   * Asynchronously register a scheduled task from structured options.
   *
   * @param options Task action, principal, and trigger configuration.
   * @param registerOptions Overwrite behavior (`force`, default `false`: registering over an existing task path rejects with `"VAEL_WIN32_ALREADY_EXISTS"` unless `force: true` is given explicitly).
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name or XML,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` if `force: false` and the task already exists, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { register } from "vael:win32/scheduler";
   *
   * await register({
   *   name: "\\Vael\\NightlySync",
   *   command: "C:\\Program Files\\Vael\\vjs.exe",
   *   trigger: { kind: "daily", startBoundary: "2026-01-01T03:00:00", intervalDays: 1 },
   * });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function register(
    options: RegisterTaskOptions,
    registerOptions?: RegisterOptions,
  ): Promise<void>;

  /**
   * Synchronously register a scheduled task from structured options.
   *
   * @param options Task action, principal, and trigger configuration.
   * @param registerOptions Overwrite behavior (`force`, default `false`: registering over an existing task path rejects with `"VAEL_WIN32_ALREADY_EXISTS"` unless `force: true` is given explicitly).
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name or XML,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` if `force: false` and the task already exists, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { registerSync } from "vael:win32/scheduler";
   *
   * registerSync({
   *   name: "\\Vael\\NightlySync",
   *   command: "C:\\Program Files\\Vael\\vjs.exe",
   *   trigger: { kind: "at-startup" },
   * });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function registerSync(
    options: RegisterTaskOptions,
    registerOptions?: RegisterOptions,
  ): void;

  /**
   * Asynchronously register a scheduled task from raw Task Scheduler XML.
   *
   * @param name Task path/name.
   * @param xml Task Scheduler 1.2 XML string.
   * @param registerOptions Overwrite behavior (`force`, default `false`: registering over an existing task path rejects with `"VAEL_WIN32_ALREADY_EXISTS"` unless `force: true` is given explicitly).
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name or XML,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` if `force: false` and the task already exists, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { buildTaskXml, registerXml } from "vael:win32/scheduler";
   *
   * const xml = buildTaskXml({
   *   name: "\\Vael\\Custom",
   *   command: "C:\\Windows\\System32\\cmd.exe",
   *   trigger: { kind: "at-startup" },
   * });
   * await registerXml("\\Vael\\Custom", xml);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function registerXml(
    name: string,
    xml: string,
    registerOptions?: RegisterOptions,
  ): Promise<void>;

  /**
   * Synchronously register a scheduled task from raw Task Scheduler XML.
   *
   * @param name Task path/name.
   * @param xml Task Scheduler 1.2 XML string.
   * @param registerOptions Overwrite behavior (`force`, default `false`: registering over an existing task path rejects with `"VAEL_WIN32_ALREADY_EXISTS"` unless `force: true` is given explicitly).
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name or XML,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` if `force: false` and the task already exists, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { buildTaskXml, registerXmlSync } from "vael:win32/scheduler";
   *
   * const xml = buildTaskXml({
   *   name: "\\Vael\\Custom",
   *   command: "C:\\Windows\\System32\\cmd.exe",
   *   trigger: { kind: "at-startup" },
   * });
   * registerXmlSync("\\Vael\\Custom", xml);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function registerXmlSync(
    name: string,
    xml: string,
    registerOptions?: RegisterOptions,
  ): void;

  /**
   * Asynchronously delete a scheduled task by name.
   *
   * @param name Task path/name.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { deleteTask } from "vael:win32/scheduler";
   *
   * await deleteTask("\\Vael\\NightlySync");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteTask(name: string): Promise<void>;

  /**
   * Synchronously delete a scheduled task by name.
   *
   * @param name Task path/name.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { deleteTaskSync } from "vael:win32/scheduler";
   *
   * deleteTaskSync("\\Vael\\NightlySync");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteTaskSync(name: string): void;

  /**
   * Asynchronously trigger an immediate run of scheduled task `name`.
   *
   * @param name Task path/name.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { run } from "vael:win32/scheduler";
   *
   * await run("\\Vael\\NightlySync");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function run(name: string): Promise<void>;

  /**
   * Synchronously trigger an immediate run of scheduled task `name`.
   *
   * @param name Task path/name.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { runSync } from "vael:win32/scheduler";
   *
   * runSync("\\Vael\\NightlySync");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function runSync(name: string): void;

  /**
   * Asynchronously stop a currently running scheduled task `name`.
   *
   * @param name Task path/name.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { stop } from "vael:win32/scheduler";
   *
   * await stop("\\Vael\\NightlySync");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function stop(name: string): Promise<void>;

  /**
   * Synchronously stop a currently running scheduled task `name`.
   *
   * @param name Task path/name.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { stopSync } from "vael:win32/scheduler";
   *
   * stopSync("\\Vael\\NightlySync");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function stopSync(name: string): void;

  /**
   * Asynchronously enable or disable scheduled task `name`.
   *
   * @param name Task path/name.
   * @param enabled `true` to enable, `false` to disable.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { setEnabled } from "vael:win32/scheduler";
   *
   * await setEnabled("\\Vael\\NightlySync", false);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setEnabled(name: string, enabled: boolean): Promise<void>;

  /**
   * Synchronously enable or disable scheduled task `name`.
   *
   * @param name Task path/name.
   * @param enabled `true` to enable, `false` to disable.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid task name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` if the task does not exist, or
   *   `"VAEL_WIN32_SYSTEM"` if `schtasks.exe` exits with an error.
   * @example
   * ```ts
   * import { setEnabledSync } from "vael:win32/scheduler";
   *
   * setEnabledSync("\\Vael\\NightlySync", true);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setEnabledSync(name: string, enabled: boolean): void;
}
