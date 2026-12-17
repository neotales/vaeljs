/**
 * macOS `launchd` LaunchAgent / LaunchDaemon management (`launchctl`) and
 * plist generation.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on macOS hosts (`renderPlist()`, `parseLaunchctlList()`, and
 * `parseLaunchctlPrint()` work on all platforms). `launchctl`
 * failures surface as `"VAEL_DARWIN_COMMAND_FAILED"` with a bounded,
 * sanitized stderr excerpt in the error message. On non-macOS platforms,
 * `isAvailable()` returns `false` and `launchctl` operations reject/throw with
 * `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. Installs no globals.
 *
 * @example
 * ```ts
 * import { isAvailable, list, renderPlist } from "vael:darwin/launchd";
 *
 * const plist = renderPlist({
 *   label: "com.example.worker",
 *   programArguments: ["/usr/local/bin/vjs", "serve"],
 *   runAtLoad: true,
 * });
 * console.log(plist.byteLength);
 * if (isAvailable()) {
 *   console.log((await list()).length);
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:darwin/launchd" {
  /**
   * Target `launchd` service domain (`"system"`, `"gui/<uid>"`, or
   * `"user/<uid>"`).
   *
   * @since 0.0.0-alpha.8
   */
  export type LaunchdDomain = "system" | `gui/${number}` | `user/${number}`;

  /**
   * Summary row parsed from `launchctl list`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface LaunchdJob {
    /**
     * Running PID, or `null` when `launchctl` reports `"-"`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly pid: number | null;

    /**
     * Last exit status code.
     *
     * @since 0.0.0-alpha.8
     */
    readonly status: number;

    /**
     * Reverse-DNS job label.
     *
     * @since 0.0.0-alpha.8
     */
    readonly label: string;
  }

  /**
   * Detailed service status parsed from `launchctl print`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface LaunchdStatus {
    /**
     * Service label.
     *
     * @since 0.0.0-alpha.8
     */
    readonly label: string;

    /**
     * Reported state (`"running"`, `"waiting"`, etc.).
     *
     * @since 0.0.0-alpha.8
     */
    readonly state: string;

    /**
     * Active PID, or `null` when not running.
     *
     * @since 0.0.0-alpha.8
     */
    readonly pid: number | null;

    /**
     * Last exit code, or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly lastExitCode: number | null;

    /**
     * Executable program path, or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly program: string | null;

    /**
     * Plist path, or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly path: string | null;

    /**
     * Frozen map of parsed top-level `key = value` properties.
     *
     * @since 0.0.0-alpha.8
     */
    readonly properties: Readonly<Record<string, string>>;
  }

  /**
   * Specification accepted by `renderPlist()`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface LaunchdPlistSpec {
    /**
     * Validated reverse-DNS job label.
     *
     * @since 0.0.0-alpha.8
     */
    label: string;

    /**
     * Non-empty executable and argument vector (`ProgramArguments`).
     *
     * @since 0.0.0-alpha.8
     */
    programArguments: readonly string[];

    /**
     * Optional working directory (`WorkingDirectory`).
     *
     * @since 0.0.0-alpha.8
     */
    workingDirectory?: string;

    /**
     * Optional environment variables (`EnvironmentVariables`).
     *
     * @since 0.0.0-alpha.8
     */
    environmentVariables?: Readonly<Record<string, string>>;

    /**
     * Whether to launch immediately upon load (`RunAtLoad`).
     *
     * @since 0.0.0-alpha.8
     */
    runAtLoad?: boolean;

    /**
     * Whether `launchd` keeps the job alive (`KeepAlive`).
     *
     * @since 0.0.0-alpha.8
     */
    keepAlive?: boolean;

    /**
     * Optional stdout log file path (`StandardOutPath`).
     *
     * @since 0.0.0-alpha.8
     */
    standardOutPath?: string;

    /**
     * Optional stderr log file path (`StandardErrorPath`).
     *
     * @since 0.0.0-alpha.8
     */
    standardErrorPath?: string;

    /**
     * Optional user account (`UserName`).
     *
     * @since 0.0.0-alpha.8
     */
    userName?: string;

    /**
     * Optional group name (`GroupName`).
     *
     * @since 0.0.0-alpha.8
     */
    groupName?: string;
  }

  /**
   * Return `true` when `/bin/launchctl` is available on this macOS host.
   *
   * @returns `true` on macOS hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:darwin/launchd";
   *
   * console.log(isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously list loaded jobs (`launchctl print <domain>` when `domain`
   * is provided, or `launchctl list` for the current session when omitted).
   *
   * @param domain Optional `launchd` domain filter.
   * @returns Promise resolving to an array of `LaunchdJob` entries.
   * @throws {TypeError} when `domain` is provided and is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_NOT_FOUND"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_LIMIT_EXCEEDED"`, `"VAEL_DARWIN_COMMAND_FAILED"`,
   *   `"VAEL_DARWIN_TIMEOUT"`, or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, list } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   console.log(await list());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function list(domain?: LaunchdDomain): Promise<readonly LaunchdJob[]>;

  /**
   * Synchronously list loaded jobs (`launchctl print <domain>` when `domain`
   * is provided, or `launchctl list` for the current session when omitted).
   *
   * @param domain Optional `launchd` domain filter.
   * @returns Frozen array of `LaunchdJob` entries.
   * @throws {TypeError} when `domain` is provided and is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_NOT_FOUND"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_LIMIT_EXCEEDED"`, `"VAEL_DARWIN_COMMAND_FAILED"`,
   *   `"VAEL_DARWIN_TIMEOUT"`, or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSync } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   console.log(listSync().length);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSync(domain?: LaunchdDomain): readonly LaunchdJob[];

  /**
   * Asynchronously inspect `label` in `domain` via `launchctl print`.
   *
   * @param domain Target domain (for example `"gui/501"` or `"system"`).
   * @param label Validated reverse-DNS job label.
   * @returns Promise resolving to `LaunchdStatus`.
   * @throws {TypeError} when `domain` or `label` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, status } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   console.log(await status("gui/501", "com.example.worker"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function status(domain: LaunchdDomain, label: string): Promise<LaunchdStatus>;

  /**
   * Synchronously inspect `label` in `domain` via `launchctl print`.
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @returns `LaunchdStatus`.
   * @throws {TypeError} when `domain` or `label` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, statusSync } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   console.log(statusSync("gui/501", "com.example.worker").state);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function statusSync(domain: LaunchdDomain, label: string): LaunchdStatus;

  /**
   * Asynchronously bootstrap (load) a `.plist` file into `domain`.
   *
   * @param domain Target domain.
   * @param plistPath Path to the job `.plist` file.
   * @throws {TypeError} when `domain` or `plistPath` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { bootstrap, isAvailable } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   await bootstrap("gui/501", "/Users/dev/Library/LaunchAgents/com.example.worker.plist");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function bootstrap(domain: LaunchdDomain, plistPath: string): Promise<void>;

  /**
   * Synchronously bootstrap (load) a `.plist` file into `domain`.
   *
   * @param domain Target domain.
   * @param plistPath Path to the job `.plist` file.
   * @throws {TypeError} when `domain` or `plistPath` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { bootstrapSync, isAvailable } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   bootstrapSync("gui/501", "/Users/dev/Library/LaunchAgents/com.example.worker.plist");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function bootstrapSync(domain: LaunchdDomain, plistPath: string): void;

  /**
   * Asynchronously boot out (unload) `label` from `domain`.
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @throws {TypeError} when `domain` or `label` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { bootout, isAvailable } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   await bootout("gui/501", "com.example.worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function bootout(domain: LaunchdDomain, label: string): Promise<void>;

  /**
   * Synchronously boot out (unload) `label` from `domain`.
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @throws {TypeError} when `domain` or `label` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { bootoutSync, isAvailable } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   bootoutSync("gui/501", "com.example.worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function bootoutSync(domain: LaunchdDomain, label: string): void;

  /**
   * Asynchronously kickstart (start or restart) `label` in `domain`.
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @param killExisting Pass `-k` to terminate an existing running instance first.
   * @throws {TypeError} when `domain` or `label` is not a string, or
   *   `killExisting` is provided and not a boolean.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, kickstart } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   await kickstart("gui/501", "com.example.worker", true);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function kickstart(
    domain: LaunchdDomain,
    label: string,
    killExisting?: boolean,
  ): Promise<void>;

  /**
   * Synchronously kickstart (start or restart) `label` in `domain`.
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @param killExisting Pass `-k` to terminate an existing running instance first.
   * @throws {TypeError} when `domain` or `label` is not a string, or
   *   `killExisting` is provided and not a boolean.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, kickstartSync } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   kickstartSync("gui/501", "com.example.worker", true);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function kickstartSync(
    domain: LaunchdDomain,
    label: string,
    killExisting?: boolean,
  ): void;

  /**
   * Asynchronously enable `label` in `domain` (`launchctl enable`).
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @throws {TypeError} when `domain` or `label` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { enable, isAvailable } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   await enable("gui/501", "com.example.worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function enable(domain: LaunchdDomain, label: string): Promise<void>;

  /**
   * Synchronously enable `label` in `domain` (`launchctl enable`).
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @throws {TypeError} when `domain` or `label` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { enableSync, isAvailable } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   enableSync("gui/501", "com.example.worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function enableSync(domain: LaunchdDomain, label: string): void;

  /**
   * Asynchronously disable `label` in `domain` (`launchctl disable`).
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @throws {TypeError} when `domain` or `label` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { disable, isAvailable } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   await disable("gui/501", "com.example.worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function disable(domain: LaunchdDomain, label: string): Promise<void>;

  /**
   * Synchronously disable `label` in `domain` (`launchctl disable`).
   *
   * @param domain Target domain.
   * @param label Validated reverse-DNS job label.
   * @throws {TypeError} when `domain` or `label` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` when
   *   `domain` is a malformed or overlong (>64 bytes) string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_COMMAND_FAILED"`, `"VAEL_DARWIN_TIMEOUT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { disableSync, isAvailable } from "vael:darwin/launchd";
   *
   * if (isAvailable()) {
   *   disableSync("gui/501", "com.example.worker");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function disableSync(domain: LaunchdDomain, label: string): void;

  /**
   * Render a validated `LaunchdPlistSpec` into XML property list bytes
   * (pure Rust, available on all platforms).
   *
   * @param spec Job specification.
   * @returns UTF-8 XML property list bytes (`Uint8Array`).
   * @throws {TypeError} when `spec` is not an object or has invalid field types.
   * @throws {Error} with `.code` `"VAEL_DARWIN_INVALID_INPUT"` (invalid label,
   *   empty `programArguments`, or NUL bytes) or `"VAEL_DARWIN_INVALID_FORMAT"`
   *   (XML plist serialization failure).
   *
   * @example
   * ```ts
   * import { renderPlist } from "vael:darwin/launchd";
   *
   * const bytes = renderPlist({
   *   label: "com.example.worker",
   *   programArguments: ["/usr/local/bin/vjs", "run"],
   *   runAtLoad: true,
   * });
   * console.log(bytes.byteLength);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function renderPlist(spec: LaunchdPlistSpec): Uint8Array;

  /**
   * Pure parser for `launchctl list` output.
   *
   * @param text Raw `launchctl list` stdout text.
   * @returns Frozen array of `LaunchdJob` entries.
   * @throws {TypeError} when `text` is not a string.
   *
   * @example
   * ```ts
   * import { parseLaunchctlList } from "vael:darwin/launchd";
   *
   * const jobs = parseLaunchctlList("PID\tStatus\tLabel\n123\t0\tcom.example.app\n");
   * console.log(jobs[0].pid, jobs[0].label);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseLaunchctlList(text: string): readonly LaunchdJob[];

  /**
   * Pure parser for `launchctl print` output.
   *
   * @param label Service label associated with the output.
   * @param text Raw `launchctl print` stdout text.
   * @returns Parsed `LaunchdStatus` record.
   * @throws {TypeError} when `label` or `text` is not a string.
   *
   * @example
   * ```ts
   * import { parseLaunchctlPrint } from "vael:darwin/launchd";
   *
   * const st = parseLaunchctlPrint("com.example.app", "\tstate = running\n\tpid = 42\n");
   * console.log(st.state, st.pid);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseLaunchctlPrint(label: string, text: string): LaunchdStatus;
}
