/**
 * Node-compatible process metadata, environment variables, working directory, and exit control.
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import process, { cwd, env, hrtime, platform } from "node:process";
 *
 * const start = hrtime.bigint();
 * console.log(platform, cwd(), env.HOME ?? "");
 * const elapsedNs = hrtime.bigint() - start;
 * console.log(`Elapsed ns: ${elapsedNs}`);
 * process.exitCode = 0;
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:process" {
  /**
   * High-resolution real-time clock helper (`process.hrtime`).
   *
   * @since 0.0.0-alpha.0
   */
  export interface HrTime {
    /**
     * Return `[seconds, nanoseconds]` tuple relative to an arbitrary time or `time`.
     *
     * @param time Optional previous `[seconds, nanoseconds]` tuple to compute a diff against.
     * @returns Two-element `[seconds, nanoseconds]` tuple.
     * @throws {TypeError} when `time` is supplied and is not a two-element `[number, number]` array.
     * @example
     * ```ts
     * import { hrtime } from "node:process";
     *
     * const start = hrtime();
     * const diff = hrtime(start);
     * console.log(diff[0], diff[1]);
     * ```
     * @since 0.0.0-alpha.0
     */
    (time?: [number, number]): [number, number];
    /**
     * Return current high-resolution time in nanoseconds as a `bigint`.
     *
     * @returns Monotonic clock reading in nanoseconds.
     * @example
     * ```ts
     * import { hrtime } from "node:process";
     *
     * const t0 = hrtime.bigint();
     * const t1 = hrtime.bigint();
     * console.log(t1 - t0);
     * ```
     * @since 0.0.0-alpha.0
     */
    bigint(): bigint;
  }

  /**
   * In CLI scripts: `[execPath, absolute script path | URL | "[eval]", ...args]`.
   * Runtime flags and CLI separators consumed by the runtime are excluded.
   * Non-Unicode OS arguments and script paths are converted to UTF-8 lossily;
   * invalid sequences are replaced with U+FFFD.
   *
   * @since 0.0.0-alpha.0
   */
  export const argv: string[];
  /**
   * Return the current working directory.
   *
   * @returns Current working directory path string.
   * @throws {Error} with `code = "EIO"` or `"EINVAL"` if the working directory cannot be queried or is not valid UTF-8.
   * @example
   * ```ts
   * import { cwd } from "node:process";
   *
   * console.log(cwd());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function cwd(): string;
  /**
   * Change the current working directory to `directory`.
   *
   * @param directory Target directory path.
   * @throws {TypeError} when `directory` is not a string.
   * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { chdir, cwd } from "node:process";
   *
   * const prev = cwd();
   * chdir("/tmp");
   * chdir(prev);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function chdir(directory: string): void;
  /**
   * Live environment variable map.
   *
   * Supports reading, setting (values are coerced to strings), checking with
   * `in`, enumerating keys, and deleting entries within the runtime context.
   *
   * @since 0.0.0-alpha.0
   */
  export const env: Record<string, string | undefined>;
  /**
   * Return the already-built module object for a shipped `node:*` builtin.
   *
   * `specifier` is normalized with a `node:` prefix when missing. Non-string
   * arguments, prototype keys (`"toString"`, `"__proto__"`, `"constructor"`),
   * and unshipped names (`"inspector"`, `"node:inspector"`) return `undefined` and never throw.
   * `node:async_hooks` is shipped on both engines (a pure-JS fallback on
   * `vjs-lite`).
   * `wasm32` does not install `node:process`.
   *
   * @param specifier Builtin name, with or without a `node:` prefix.
   * @returns The shipped module object, or `undefined` when it is not in the active engine's map.
   * @example
   * ```ts
   * import { getBuiltinModule } from "node:process";
   *
   * const fs = getBuiltinModule("fs");
   * const missing = getBuiltinModule("inspector");
   * console.log(typeof fs, missing);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function getBuiltinModule(specifier: string): object | undefined;
  /**
   * Terminate the process synchronously with `code`.
   *
   * Uses `process.exitCode` (default `0`) when `code` is `undefined` or
   * `null`. Emits `'exit'` (never `'beforeExit'`), then terminates
   * immediately: pending timers and handles do not run afterwards.
   * Never returns on success.
   *
   * @param code Optional integer exit status code.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` for non-numeric/non-string values.
   * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` for non-integer or unsafe values.
   * @example
   * ```ts
   * import { exit } from "node:process";
   *
   * exit(0);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function exit(code?: number): never;
  /**
   * Exit code to use when the process exits normally. `undefined`/`null`
   * clears it; numbers and numeric strings must be safe integers.
   *
   * @since 0.0.0-alpha.0
   */
  export let exitCode: number | undefined;
  /**
   * Operating system platform identifier (such as `"linux"`, `"darwin"`, or `"win32"`).
   *
   * @since 0.0.0-alpha.0
   */
  export const platform: string;
  /**
   * CPU architecture identifier (such as `"x64"` or `"arm64"`).
   *
   * @since 0.0.0-alpha.0
   */
  export const arch: string;
  /**
   * Current process ID.
   *
   * @since 0.0.0-alpha.0
   */
  export const pid: number;
  /**
   * Return the numeric real user ID of the current process on Unix.
   *
   * On Windows this API is unavailable (`undefined`), matching Node.js.
   *
   * @returns Numeric user ID, or `undefined` when unavailable.
   * @example
   * ```ts
   * import { getuid } from "node:process";
   *
   * if (typeof getuid === "function") {
   *   console.log(getuid());
   * }
   * ```
   * @since 0.0.0-alpha.21
   */
  export const getuid: (() => number) | undefined;
  /**
   * Return the numeric effective user ID of the current process on Unix.
   *
   * On Windows this API is unavailable (`undefined`), matching Node.js.
   *
   * @returns Numeric effective user ID, or `undefined` when unavailable.
   * @example
   * ```ts
   * import { geteuid } from "node:process";
   *
   * if (typeof geteuid === "function") {
   *   console.log(geteuid());
   * }
   * ```
   * @since 0.0.0-alpha.21
   */
  export const geteuid: (() => number) | undefined;
  /**
   * Return the numeric real group ID of the current process on Unix.
   *
   * On Windows this API is unavailable (`undefined`), matching Node.js.
   *
   * @returns Numeric group ID, or `undefined` when unavailable.
   * @example
   * ```ts
   * import { getgid } from "node:process";
   *
   * if (typeof getgid === "function") {
   *   console.log(getgid());
   * }
   * ```
   * @since 0.0.0-alpha.21
   */
  export const getgid: (() => number) | undefined;
  /**
   * Return the numeric effective group ID of the current process on Unix.
   *
   * On Windows this API is unavailable (`undefined`), matching Node.js.
   *
   * @returns Numeric effective group ID, or `undefined` when unavailable.
   * @example
   * ```ts
   * import { getegid } from "node:process";
   *
   * if (typeof getegid === "function") {
   *   console.log(getegid());
   * }
   * ```
   * @since 0.0.0-alpha.21
   */
  export const getegid: (() => number) | undefined;
  /**
   * Return the supplementary group IDs of the current process on Unix.
   *
   * On Windows this API is unavailable (`undefined`), matching Node.js.
   *
   * @returns Array of numeric supplementary group IDs, or `undefined` when unavailable.
   * @example
   * ```ts
   * import { getgroups } from "node:process";
   *
   * if (typeof getgroups === "function") {
   *   console.log(getgroups());
   * }
   * ```
   * @since 0.0.0-alpha.21
   */
  export const getgroups: (() => number[]) | undefined;
  /**
   * Parent process ID (`0` when unavailable).
   *
   * @since 0.0.0-alpha.24
      */
  export const ppid: number;
  /**
   * Read (`umask()`) or set (`umask(mask)`, returning the previous mask)
   * the process file mode creation mask. Always `0` on Windows.
   *
   * @example
   * ```ts
   * import { umask } from "node:process";
   *
   * umask(0o022);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function umask(mask?: number): number;
  /**
   * Send `signal` (name like `"SIGTERM"` or a number; default `SIGTERM`)
   * to `pid` (`0` = own process group, negative = process group).
   *
   * @returns `true` on success.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` for non-numeric `pid`.
   * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` for out-of-range `pid`.
   * @throws {TypeError} with `code = "ERR_UNKNOWN_SIGNAL"` for unknown signal names.
   * @throws {Error} with `code = "ESRCH"`/`"EPERM"`/`"EINVAL"` for OS failures.
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { kill } from "node:process";
   *
   * kill(process.pid, 0);
   * ```
   */
  export function kill(pid: number, signal?: number | string): boolean;
  /** Memory usage snapshot returned by {@link memoryUsage}. @since 0.0.0-alpha.24 */
  export interface MemoryUsage {
    /** Resident set size in bytes. */
    rss: number;
    /** Heap allocated size in bytes (engine heap when available). */
    heapTotal: number;
    /** Heap used size in bytes. */
    heapUsed: number;
    /** External (off-heap) memory in bytes; `0` in VaelJS. */
    external: number;
    /** ArrayBuffer memory in bytes; `0` in VaelJS. */
    arrayBuffers: number;
  }
  /**
   * Return memory usage statistics.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { memoryUsage } from "node:process";
   *
   * console.log(memoryUsage().rss);
   * ```
   */
  export function memoryUsage(): MemoryUsage;
  /** CPU time usage in microseconds, as returned by {@link cpuUsage} and {@link threadCpuUsage}. */
  export interface CpuUsage {
    user: number;
    system: number;
  }
  /**
   * Return CPU time usage in microseconds, optionally relative to `previousValue`.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { cpuUsage } from "node:process";
   *
   * console.log(cpuUsage().user);
   * ```
   */
  export function cpuUsage(previousValue?: CpuUsage): CpuUsage;
  /** Resource usage returned by {@link resourceUsage}. @since 0.0.0-alpha.24 */
  export interface ResourceUsage {
    userCPUTime: number;
    systemCPUTime: number;
    maxRSS: number;
    sharedMemorySize: number;
    unsharedDataSize: number;
    unsharedStackSize: number;
    minorPageFault: number;
    majorPageFault: number;
    swappedOut: number;
    fsRead: number;
    fsWrite: number;
    ipcSent: number;
    ipcReceived: number;
    signalsCount: number;
    voluntaryContextSwitches: number;
    involuntaryContextSwitches: number;
  }
  /**
   * Return per-process resource usage (`getrusage` on Unix; CPU/memory
   * counters on Windows).
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { resourceUsage } from "node:process";
   *
   * console.log(resourceUsage().maxRSS);
   * ```
   */
  export function resourceUsage(): ResourceUsage;
  /**
   * Return current-thread CPU time usage in microseconds, optionally
   * relative to a previous `threadCpuUsage()` result.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { threadCpuUsage } from "node:process";
   *
   * console.log(threadCpuUsage().user);
   * ```
   */
  export function threadCpuUsage(previousValue?: CpuUsage): CpuUsage;
  /**
   * Return available system memory in bytes.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { availableMemory } from "node:process";
   *
   * console.log(availableMemory());
   * ```
   */
  export function availableMemory(): number;
  /**
   * Return constrained memory in bytes (physical total in VaelJS).
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { constrainedMemory } from "node:process";
   *
   * console.log(constrainedMemory());
   * ```
   */
  export function constrainedMemory(): number;
  /** Release info returned by {@link release}. @since 0.0.0-alpha.24 */
  export interface ProcessRelease {
    name: string;
    lts: string;
    sourceUrl: string;
    headersUrl: string;
  }
  /**
   * Node release information (VaelJS reports the `node` compatibility
   * surface with empty LTS/URL fields).
   *
   * @since 0.0.0-alpha.24
   */
  export const release: ProcessRelease;
  /** Build configuration returned by {@link config}. @since 0.0.0-alpha.24 */
  export interface ProcessConfig {
    variables: Record<string, string | number | boolean>;
  }
  /**
   * Build-time configuration variables (supported subset).
   *
   * @since 0.0.0-alpha.24
   */
  export const config: ProcessConfig;
  /**
   * Flags allowed in `NODE_OPTIONS`-style environment variables.
   *
   * @since 0.0.0-alpha.24
   */
  export const allowedNodeEnvironmentFlags: ReadonlySet<string>;
  /**
   * Process title (settable; stored in-process only).
   *
   * @since 0.0.0-alpha.24
   */
  export let title: string;
  /**
   * Abort the process with `SIGABRT` (never returns).
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { abort } from "node:process";
   *
   * abort();
   * ```
   */
  export function abort(): never;
  /**
   * Exit immediately without emitting `'exit'`/`'beforeExit'`.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { reallyExit } from "node:process";
   *
   * reallyExit(1);
   * ```
   */
  export function reallyExit(code?: number): never;
  /**
   * Return `process.stdin`.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { openStdin } from "node:process";
   *
   * const stdin = openStdin();
   * ```
   */
  export function openStdin(): ProcessReadableStream;
  /**
   * Load environment variables from a dotenv file (`.env` by default)
   * without overwriting variables that are already set.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { loadEnvFile } from "node:process";
   *
   * loadEnvFile(".env");
   * ```
   */
  export function loadEnvFile(path?: string): void;
  /**
   * Whether an uncaught-exception capture callback is registered.
   * @example
   * ```ts
   * import { hasUncaughtExceptionCaptureCallback } from "node:process";
   *
   * console.log(hasUncaughtExceptionCaptureCallback());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function hasUncaughtExceptionCaptureCallback(): boolean;
  /**
   * Set (or clear with `null`) the uncaught-exception capture callback.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { setUncaughtExceptionCaptureCallback } from "node:process";
   *
   * setUncaughtExceptionCaptureCallback((err) => console.error(err));
   * ```
   */
  export function setUncaughtExceptionCaptureCallback(fn: ((err: Error) => void) | null): void;
  /**
   * Add an uncaught-exception capture callback.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { addUncaughtExceptionCaptureCallback } from "node:process";
   *
   * addUncaughtExceptionCaptureCallback((err) => console.error(err));
   * ```
   */
  export function addUncaughtExceptionCaptureCallback(fn: (err: Error) => void): void;
  /**
   * Names of active resources (empty in VaelJS; no handle is tracked).
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { getActiveResourcesInfo } from "node:process";
   *
   * console.log(getActiveResourcesInfo());
   * ```
   */
  export function getActiveResourcesInfo(): string[];
  /** Inspector port (no inspector is attached in VaelJS). @since 0.0.0-alpha.24 */
  export const debugPort: number;
  /**
   * Legacy internal binding access; always throws `No such module`.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { binding } from "node:process";
   *
   * binding("http_parser");
   * ```
   */
  export function binding(name?: string): never;
  /**
   * Replace the current process image; unsupported in VaelJS.
   *
   * @throws {Error} with `code = "ERR_UNSUPPORTED"`.
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { execve } from "node:process";
   *
   * execve("/bin/true", [], {});
   * ```
   */
  export function execve(file: string, args?: string[], env?: Record<string, string>): never;
  /** Internal module load list (empty in VaelJS). @since 0.0.0-alpha.24 */
  export const moduleLoadList: string[];
  /**
   * No-op (kept for Node parity).
   * @example
   * ```ts
   * import { ref } from "node:process";
   *
   * ref();
   * ```
   * @since 0.0.0-alpha.24
   */
  export function ref(): void;
  /**
   * No-op (kept for Node parity).
   * @example
   * ```ts
   * import { unref } from "node:process";
   *
   * unref();
   * ```
   * @since 0.0.0-alpha.24
   */
  export function unref(): void;
  /** IPC channel; `undefined` when not spawned with IPC. @since 0.0.0-alpha.24 */
  export const channel: unknown;
  /** Permission model handle; `undefined` (model not enabled) in VaelJS. @since 0.0.0-alpha.24 */
  export const permission: { has(permission: string, path?: string): boolean } | undefined;
  /** Diagnostic report helpers (minimal snapshot). @since 0.0.0-alpha.24 */
  export const report: {
    /**
     * Return a diagnostic report snapshot.
     * @example
     * ```ts
     * import { report } from "node:process";
     *
     * console.log(Object.keys(report.getReport()));
     * ```
     * @since 0.0.0-alpha.24
     */
    getReport(): Record<string, unknown>;
    /**
     * Write a diagnostic report; returns the filename (empty in VaelJS).
     * @example
     * ```ts
     * import { report } from "node:process";
     *
     * console.log(report.writeReport());
     * ```
     * @since 0.0.0-alpha.24
     */
    writeReport(filename?: string, error?: Error): string;
    directory: string;
    filename: string;
    compact: boolean;
    excludeNetwork: boolean;
    signal: string;
    reportOnFatalError: boolean;
    reportOnSignal: boolean;
    reportOnUncaughtException: boolean;
    excludeEnv: boolean;
  };
  /**
   * Set the real user ID (number or username) on Unix; `undefined` on Windows.
   *
   * @since 0.0.0-alpha.24
   */
  export const setuid: ((uid: number | string) => void) | undefined;
  /** Set the effective user ID on Unix; `undefined` on Windows. @since 0.0.0-alpha.24 */
  export const seteuid: ((uid: number) => void) | undefined;
  /** Set the real group ID (number or group name) on Unix; `undefined` on Windows. @since 0.0.0-alpha.24 */
  export const setgid: ((gid: number | string) => void) | undefined;
  /** Set the effective group ID on Unix; `undefined` on Windows. @since 0.0.0-alpha.24 */
  export const setegid: ((gid: number) => void) | undefined;
  /** Set supplementary group IDs on Unix; `undefined` on Windows. @since 0.0.0-alpha.24 */
  export const setgroups: ((groups: number[]) => void) | undefined;
  /** Initialize supplementary groups for a user on Unix; `undefined` on Windows. @since 0.0.0-alpha.24 */
  export const initgroups: ((user: string, gid: number) => void) | undefined;
  /**
   * Runtime Node-compatibility version string (for example `"v22.0.0"`).
   *
   * @since 0.0.0-alpha.0
   */
  export const version: string;
  /**
   * Runtime component version map.
   *
   * `node` and `vjs` are always present. V8 builds add `v8`; Lite builds add
   * `quickjs`. `napi` is present only when native addons are authorized for
   * this runtime (`--allow-native`); it is absent by default, on builds without
   * the `native-addons` feature, and inside `node:worker_threads`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface ProcessVersions {
    /** Node-API bridge version, only while native addons are authorized. */
    napi?: string;
    /** Node-compatibility version. */
    node: string;
    /** VaelJS version (also mirrored as `vaeljs` on both engines). */
    vjs: string;
    /** VaelJS version alias, present on both engines. */
    vaeljs?: string;
    /** V8 version on the `vjs` runtime. */
    v8?: string;
    /** QuickJS version on the `vjs-lite` runtime. */
    quickjs?: string;
    [key: string]: string | undefined;
  }

  /**
   * Runtime component version map (includes `node`, `vjs` and `vaeljs` on
   * both engines, plus `v8` on V8 or `quickjs` on Lite).
   *
   * @since 0.0.0-alpha.0
   */
  export const versions: Readonly<ProcessVersions>;
  /**
   * Runtime capability flags mirroring Node's `process.features`.
   *
   * `require_module` is always `true` because confined synchronous
   * ESM-from-CJS loading is supported on both engines. The TLS flags are
   * `true` on `vjs` only, where the native TLS backend exists.
   *
   * @example
   * ```ts
   * import process from "node:process";
   *
   * if (process.features.tls) {
   *   console.log("TLS transport is available");
   * }
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export interface ProcessFeatures {
    /** Whether the inspector is available. @since 0.0.0-alpha.14 */
    readonly inspector: boolean;
    /** Whether this is a debug build. @since 0.0.0-alpha.14 */
    readonly debug: boolean;
    /** Whether libuv is used. @since 0.0.0-alpha.14 */
    readonly uv: boolean;
    /** Whether IPv6 is supported. @since 0.0.0-alpha.14 */
    readonly ipv6: boolean;
    /** Whether TLS ALPN is supported. @since 0.0.0-alpha.14 */
    readonly tls_alpn: boolean;
    /** Whether TLS SNI is supported. @since 0.0.0-alpha.14 */
    readonly tls_sni: boolean;
    /** Whether TLS OCSP is supported. @since 0.0.0-alpha.14 */
    readonly tls_ocsp: boolean;
    /** Whether TLS is supported. @since 0.0.0-alpha.14 */
    readonly tls: boolean;
    /** Whether OpenSSL is BoringSSL. @since 0.0.0-alpha.14 */
    readonly openssl_is_boringssl: boolean;
    /** Whether built-ins are cached. @since 0.0.0-alpha.14 */
    readonly cached_builtins: boolean;
    /** Whether synchronous ESM-from-CJS loading is supported. @since 0.0.0-alpha.14 */
    readonly require_module: boolean;
    /** Whether DTLS is supported. @since 0.0.0-alpha.14 */
    readonly dtls: boolean;
    /** Whether QUIC is supported. @since 0.0.0-alpha.14 */
    readonly quic: boolean;
    /** Erasable TypeScript mode. @since 0.0.0-alpha.14 */
    readonly typescript: "strip";
  }
  /**
   * Frozen runtime capability flags (`process.features`).
   *
   * @since 0.0.0-alpha.14
   */
  export const features: Readonly<ProcessFeatures>;
  /**
   * Standard input stream interface exposed as `process.stdin`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ProcessReadableStream {
    /** File descriptor number (`0` for stdin). @since 0.0.0-alpha.2 */
    readonly fd: number;
    /** Whether the stream is connected to an interactive terminal (TTY). @since 0.0.0-alpha.2 */
    readonly isTTY?: boolean;
    /**
     * Set character encoding for decoded data events.
     *
     * @example
     * ```ts
     * import { stdin } from "node:process";
     *
     * stdin.setEncoding("utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    setEncoding(encoding: string): this;
    /**
     * Read buffered data synchronously if available.
     *
     * @example
     * ```ts
     * import { stdin } from "node:process";
     *
     * const chunk = stdin.read(64);
     * console.log(chunk);
     * ```
     * @since 0.0.0-alpha.2
     */
    read(size?: number): unknown;
    /**
     * Pause data events.
     *
     * @example
     * ```ts
     * import { stdin } from "node:process";
     *
     * stdin.pause();
     * ```
     * @since 0.0.0-alpha.2
     */
    pause(): this;
    /**
     * Resume data events.
     *
     * @example
     * ```ts
     * import { stdin } from "node:process";
     *
     * stdin.resume();
     * ```
     * @since 0.0.0-alpha.2
     */
    resume(): this;
    /**
     * Register a stream event listener.
     *
     * @example
     * ```ts
     * import { stdin } from "node:process";
     *
     * stdin.on("data", (chunk) => console.log(chunk));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time stream event listener.
     *
     * @example
     * ```ts
     * import { stdin } from "node:process";
     *
     * stdin.once("end", () => console.log("EOF"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove a stream event listener.
     *
     * @example
     * ```ts
     * import { stdin } from "node:process";
     *
     * const onData = (chunk: unknown) => console.log(chunk);
     * stdin.on("data", onData);
     * stdin.off("data", onData);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Iterate asynchronously over stdin chunks.
     *
     * @example
     * ```ts
     * import { stdin } from "node:process";
     *
     * for await (const chunk of stdin) {
     *   console.log(chunk);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<any>;
  }

  /**
   * Standard output/error stream interface exposed as `process.stdout` and `process.stderr`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ProcessWritableStream {
    /** File descriptor number (`1` for stdout, `2` for stderr). @since 0.0.0-alpha.2 */
    readonly fd: number;
    /** Whether the stream is connected to an interactive terminal (TTY). @since 0.0.0-alpha.2 */
    readonly isTTY?: boolean;
    /**
     * Color depth in bits; available when connected to a TTY.
     *
     * @example
     * ```ts
     * import { stdout } from "node:process";
     * console.log(stdout.getColorDepth?.());
     * ```
     */
    getColorDepth?(env?: Record<string, string | undefined>): number;
    /**
     * Whether at least `count` colors are supported; available on a TTY.
     *
     * @example
     * ```ts
     * import { stdout } from "node:process";
     * console.log(stdout.hasColors?.(256));
     * ```
     */
    hasColors?(count?: number, env?: Record<string, string | undefined>): boolean;
    /**
     * Whether at least 16 colors are supported with the given environment.
     *
     * @example
     * ```ts
     * import { stdout } from "node:process";
     * console.log(stdout.hasColors?.({ TERM: "dumb" }));
     * ```
     */
    hasColors?(env?: Record<string, string | undefined>): boolean;
    /** Terminal column width when `isTTY` is `true`; refreshed on resize. @since 0.0.0-alpha.2 */
    columns?: number;
    /** Terminal row height when `isTTY` is `true`; refreshed on resize. @since 0.0.0-alpha.2 */
    rows?: number;
    /**
     * Current `[columns, rows]` terminal size; available on a TTY.
     * @since 0.0.0-alpha.24
        * @example
   * ```ts
   * import { getWindowSize } from "node:process";
   *
   * console.log(stdout.getWindowSize?.());
   * ```
   */
    getWindowSize?(): [number | undefined, number | undefined];
    /**
     * Move the cursor to absolute coordinates; available on a TTY.
     * @since 0.0.0-alpha.24
        * @example
   * ```ts
   * import { cursorTo } from "node:process";
   *
   * stdout.cursorTo?.(0, 0);
   * ```
   */
    cursorTo?(x: number, y?: number | (() => void), callback?: () => void): boolean;
    /**
     * Move the cursor relative to its current position; available on a TTY.
     * @since 0.0.0-alpha.24
        * @example
   * ```ts
   * import { moveCursor } from "node:process";
   *
   * stdout.moveCursor?.(1, 0);
   * ```
   */
    moveCursor?(dx: number, dy: number, callback?: () => void): boolean;
    /**
     * Clear the current line in the specified direction; available on a TTY.
     * @since 0.0.0-alpha.24
        * @example
   * ```ts
   * import { clearLine } from "node:process";
   *
   * stdout.clearLine?.(0);
   * ```
   */
    clearLine?(dir: -1 | 0 | 1, callback?: () => void): boolean;
    /**
     * Clear the screen from the cursor downward; available on a TTY.
     * @since 0.0.0-alpha.24
        * @example
   * ```ts
   * import { clearScreenDown } from "node:process";
   *
   * stdout.clearScreenDown?.();
   * ```
   */
    clearScreenDown?(callback?: () => void): boolean;
    /**
     * Write string or byte data to the stream.
     *
     * @param chunk String or byte view to write.
     * @param callback Optional completion callback.
     * @returns Always `true`: VaelJS stdio writes are synchronous and unbuffered, so backpressure is never signalled.
     * @example
     * ```ts
     * import { stdout } from "node:process";
     *
     * stdout.write("hello\n");
     * ```
     * @example
     * ```ts
     * import { stdout } from "node:process";
     *
     * stdout.write("hello\n", "utf8", () => {
     *   console.log("flushed");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array | ArrayBufferView, callback?: (err?: Error | null) => void): boolean;
    /**
     * Write string data with an explicit encoding to the stream.
     *
     * @param chunk String to write.
     * @param encoding Character encoding.
     * @param callback Optional completion callback.
     * @returns Always `true`: VaelJS stdio writes are synchronous and unbuffered, so backpressure is never signalled.
     * @since 0.0.0-alpha.2
     */
    write(
      chunk: string,
      encoding: string,
      callback?: (err?: Error | null) => void,
    ): boolean;
    /**
     * Register a stream event listener.
     *
     * @example
     * ```ts
     * import { stdout } from "node:process";
     *
     * stdout.on("drain", () => console.log("drained"));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time stream event listener.
     *
     * @example
     * ```ts
     * import { stderr } from "node:process";
     *
     * stderr.once("drain", () => console.log("stderr ready"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove a stream event listener.
     *
     * @example
     * ```ts
     * import { stdout } from "node:process";
     *
     * const onDrain = () => {};
     * stdout.on("drain", onDrain);
     * stdout.off("drain", onDrain);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
  }

  /**
   * Full `process` object type exported as the default export of `"node:process"`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ProcessObject {
    /** The Node process brand (`Object.prototype.toString.call(process)`). */
    readonly [Symbol.toStringTag]: "process";
    /** Command-line arguments passed to the runtime. @since 0.0.0-alpha.0 */
    readonly argv: typeof argv;
    /** Original value of `argv[0]` passed at startup. @since 0.0.0-alpha.2 */
    readonly argv0: typeof argv0;
    /** Absolute pathname of the executable that started the runtime. @since 0.0.0-alpha.2 */
    readonly execPath: typeof execPath;
    /** Runtime-specific command-line flags passed before the script path. @since 0.0.0-alpha.2 */
    readonly execArgv: typeof execArgv;
    /** Return the current working directory. @since 0.0.0-alpha.0 */
    cwd: typeof cwd;
    /** Change the current working directory. @since 0.0.0-alpha.0 */
    chdir: typeof chdir;
    /** Live environment variable map. @since 0.0.0-alpha.0 */
    readonly env: typeof env;
    /** Terminate the process synchronously. @since 0.0.0-alpha.0 */
    exit: typeof exit;
    /** Exit code used when the process exits normally. @since 0.0.0-alpha.0 */
    exitCode: number | undefined;
    /** Operating system platform identifier. @since 0.0.0-alpha.0 */
    readonly platform: typeof platform;
    /** CPU architecture identifier. @since 0.0.0-alpha.0 */
    readonly arch: typeof arch;
    /** Current process ID. @since 0.0.0-alpha.0 */
    readonly pid: typeof pid;
    /** Return the numeric real user ID on Unix (`undefined` on Windows). @since 0.0.0-alpha.21 */
    getuid?: () => number;
    /** Return the numeric effective user ID on Unix (`undefined` on Windows). @since 0.0.0-alpha.21 */
    geteuid?: () => number;
    /** Return the numeric real group ID on Unix (`undefined` on Windows). @since 0.0.0-alpha.21 */
    getgid?: () => number;
    /** Return the numeric effective group ID on Unix (`undefined` on Windows). @since 0.0.0-alpha.21 */
    getegid?: () => number;
    /** Return supplementary group IDs on Unix (`undefined` on Windows). @since 0.0.0-alpha.21 */
    getgroups?: () => number[];
    /** Parent process ID. @since 0.0.0-alpha.24 */
    readonly ppid: typeof ppid;
    /** Read or set the file mode creation mask. @since 0.0.0-alpha.24 */
    umask: typeof umask;
    /** Send a signal to a process. @since 0.0.0-alpha.24 */
    kill: typeof kill;
    /** Return memory usage statistics. @since 0.0.0-alpha.24 */
    memoryUsage: typeof memoryUsage;
    /** Return CPU time usage. @since 0.0.0-alpha.24 */
    cpuUsage: typeof cpuUsage;
    /** Return resource usage. @since 0.0.0-alpha.24 */
    resourceUsage: typeof resourceUsage;
    /** Return thread CPU time usage. @since 0.0.0-alpha.24 */
    threadCpuUsage: typeof threadCpuUsage;
    /** Return available system memory. @since 0.0.0-alpha.24 */
    availableMemory: typeof availableMemory;
    /** Return constrained memory. @since 0.0.0-alpha.24 */
    constrainedMemory: typeof constrainedMemory;
    /** Release information. @since 0.0.0-alpha.24 */
    readonly release: typeof release;
    /** Build configuration. @since 0.0.0-alpha.24 */
    readonly config: typeof config;
    /** Allowed environment flags. @since 0.0.0-alpha.24 */
    readonly allowedNodeEnvironmentFlags: typeof allowedNodeEnvironmentFlags;
    /** Process title. @since 0.0.0-alpha.24 */
    title: string;
    /** Abort with SIGABRT. @since 0.0.0-alpha.24 */
    abort: typeof abort;
    /** Exit without exit events. @since 0.0.0-alpha.24 */
    reallyExit: typeof reallyExit;
    /** Return `process.stdin`. @since 0.0.0-alpha.24 */
    openStdin: typeof openStdin;
    /** Load a dotenv file into `process.env`. @since 0.0.0-alpha.24 */
    loadEnvFile: typeof loadEnvFile;
    /** Whether an uncaught-exception capture callback is registered. @since 0.0.0-alpha.24 */
    hasUncaughtExceptionCaptureCallback: typeof hasUncaughtExceptionCaptureCallback;
    /** Set the uncaught-exception capture callback. @since 0.0.0-alpha.24 */
    setUncaughtExceptionCaptureCallback: typeof setUncaughtExceptionCaptureCallback;
    /** Add an uncaught-exception capture callback. @since 0.0.0-alpha.24 */
    addUncaughtExceptionCaptureCallback: typeof addUncaughtExceptionCaptureCallback;
    /** Active resource names (empty in VaelJS). @since 0.0.0-alpha.24 */
    getActiveResourcesInfo: typeof getActiveResourcesInfo;
    /** Inspector port. @since 0.0.0-alpha.24 */
    readonly debugPort: typeof debugPort;
    /** Legacy binding access (always throws). @since 0.0.0-alpha.24 */
    binding: typeof binding;
    /** Replace process image (unsupported). @since 0.0.0-alpha.24 */
    execve: typeof execve;
    /** Internal module load list. @since 0.0.0-alpha.24 */
    readonly moduleLoadList: typeof moduleLoadList;
    /** No-op handle ref. @since 0.0.0-alpha.24 */
    ref: typeof ref;
    /** No-op handle unref. @since 0.0.0-alpha.24 */
    unref: typeof unref;
    /** IPC channel (`undefined` without IPC). @since 0.0.0-alpha.24 */
    readonly channel: typeof channel;
    /** Permission model handle (`undefined` in VaelJS). @since 0.0.0-alpha.24 */
    readonly permission: typeof permission;
    /** Diagnostic report helpers. @since 0.0.0-alpha.24 */
    readonly report: typeof report;
    /** Set real user ID on Unix. @since 0.0.0-alpha.24 */
    setuid?: (uid: number | string) => void;
    /** Set effective user ID on Unix. @since 0.0.0-alpha.24 */
    seteuid?: (uid: number) => void;
    /** Set real group ID on Unix. @since 0.0.0-alpha.24 */
    setgid?: (gid: number | string) => void;
    /** Set effective group ID on Unix. @since 0.0.0-alpha.24 */
    setegid?: (gid: number) => void;
    /** Set supplementary groups on Unix. @since 0.0.0-alpha.24 */
    setgroups?: (groups: number[]) => void;
    /** Initialize supplementary groups on Unix. @since 0.0.0-alpha.24 */
    initgroups?: (user: string, gid: number) => void;
    /** Prepend a process event listener. @since 0.0.0-alpha.24 */
    prependListener: typeof prependListener;
    /** Prepend a one-time process event listener. @since 0.0.0-alpha.24 */
    prependOnceListener: typeof prependOnceListener;
    /** Return raw process event listeners. @since 0.0.0-alpha.24 */
    rawListeners: typeof rawListeners;
    /** Runtime Node-compatibility version string. @since 0.0.0-alpha.0 */
    readonly version: typeof version;
    /** Runtime component version map. @since 0.0.0-alpha.0 */
    readonly versions: typeof versions;
    /** Frozen runtime capability flags. @since 0.0.0-alpha.14 */
    readonly features: typeof features;
    /** High-resolution timer function with `.bigint()`. @since 0.0.0-alpha.0 */
    readonly hrtime: typeof hrtime;
    /** Standard input stream. @since 0.0.0-alpha.2 */
    readonly stdin: typeof stdin;
    /** Standard output stream. @since 0.0.0-alpha.2 */
    readonly stdout: typeof stdout;
    /** Standard error stream. @since 0.0.0-alpha.2 */
    readonly stderr: typeof stderr;
    /** Schedule a callback on the next-tick queue. @since 0.0.0-alpha.2 */
    nextTick: typeof nextTick;
    /** Return process uptime in seconds. @since 0.0.0-alpha.2 */
    uptime: typeof uptime;
    /** Register a process event listener. @since 0.0.0-alpha.2 */
    on: typeof on;
    /** Register a one-time process event listener. @since 0.0.0-alpha.2 */
    once: typeof once;
    /** Remove a process event listener. @since 0.0.0-alpha.2 */
    off: typeof off;
    /** Emit an event on `process`. @since 0.0.0-alpha.2 */
    emit: typeof emit;
    /** Alias for `on`. @since 0.0.0-alpha.2 */
    addListener: typeof addListener;
    /** Alias for `off`. @since 0.0.0-alpha.2 */
    removeListener: typeof removeListener;
    /** Remove all listeners for an event or all events. @since 0.0.0-alpha.2 */
    removeAllListeners: typeof removeAllListeners;
    /** Return registered listeners for an event. @since 0.0.0-alpha.2 */
    listeners: typeof listeners;
    /** Return listener count for an event. @since 0.0.0-alpha.2 */
    listenerCount: typeof listenerCount;
    /** Resolve a built-in module object without throwing on unknown specifiers. @since 0.0.0-alpha.14 */
    getBuiltinModule: typeof getBuiltinModule;
    /** Compatibility boolean flag indicating `setSourceMapsEnabled` state (no runtime source-map rewriting is performed). @since 0.0.0-alpha.14 */
    readonly sourceMapsEnabled: boolean;
    /** Set the compatibility boolean flag returned by `process.sourceMapsEnabled` (no runtime source-map rewriting is performed). @since 0.0.0-alpha.14 */
    setSourceMapsEnabled: typeof setSourceMapsEnabled;
    /** Emit a process warning event and write formatted warning output to `stderr`. @since 0.0.0-alpha.14 */
    emitWarning: typeof emitWarning;
    /** Load a trusted native addon into `module.exports`. Only available on V8 builds compiled with the opt-in `native-addons` feature and `--allow-native`; otherwise throws `ERR_NATIVE_NOT_BUILT` (V8) or `ERR_NATIVE_UNSUPPORTED_ENGINE` (Lite). @since 0.0.0-alpha.17 */
    dlopen: typeof dlopen;
  }

  /**
   * High-resolution timer function with `.bigint()`.
   *
   * @since 0.0.0-alpha.0
   */
  export const hrtime: HrTime;
  /**
   * Standard input stream (`fd 0`).
   *
   * @since 0.0.0-alpha.2
   */
  export const stdin: ProcessReadableStream;
  /**
   * Standard output stream (`fd 1`).
   *
   * @since 0.0.0-alpha.2
   */
  export const stdout: ProcessWritableStream;
  /**
   * Standard error stream (`fd 2`).
   *
   * @since 0.0.0-alpha.2
   */
  export const stderr: ProcessWritableStream;
  /**
   * Original value of `argv[0]` passed when the runtime started.
   *
   * @since 0.0.0-alpha.2
   */
  export const argv0: string;
  /**
   * Absolute pathname of the executable that started the runtime.
   *
   * @since 0.0.0-alpha.2
   */
  export const execPath: string;
  /**
   * Runtime-specific command-line options passed before the script path.
   *
   * @since 0.0.0-alpha.2
   */
  export const execArgv: readonly string[];
  /**
   * Schedule `callback` to run on the next-tick queue after the current synchronous turn.
   *
   * @param callback Function invoked on the next tick.
   * @param args Additional arguments forwarded to `callback`.
   * @throws {TypeError} when `callback` is not a function.
   * @example
   * ```ts
   * import { nextTick } from "node:process";
   *
   * nextTick((label: string) => {
   *   console.log(label);
   * }, "deferred");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function nextTick<TArgs extends any[]>(
    callback: (...args: TArgs) => void,
    ...args: TArgs
  ): void;
  /**
   * Return the number of seconds the current process has been running.
   *
   * @returns Process uptime in seconds.
   * @example
   * ```ts
   * import { uptime } from "node:process";
   *
   * console.log(uptime().toFixed(3));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function uptime(): number;
  /**
   * Register a listener for process event `eventName`.
   *
   * @param eventName Event name or symbol.
   * @param listener Callback invoked when `eventName` is emitted.
   * @returns The `process` object for chaining.
   * @example
   * ```ts
   * import { on } from "node:process";
   *
   * on("beforeExit", (code) => {
   *   console.log("exiting with", code);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function on(
    eventName: string | symbol,
    listener: (...args: any[]) => void,
  ): ProcessObject;
  /**
   * Register a one-time listener for process event `eventName`.
   *
   * @param eventName Event name or symbol.
   * @param listener Callback invoked at most once.
   * @returns The `process` object for chaining.
   * @example
   * ```ts
   * import { once } from "node:process";
   *
   * once("exit", (code) => {
   *   console.log("exited", code);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function once(
    eventName: string | symbol,
    listener: (...args: any[]) => void,
  ): ProcessObject;
  /**
   * Remove `listener` from process event `eventName`.
   *
   * @param eventName Event name or symbol.
   * @param listener Listener function to remove.
   * @returns The `process` object for chaining.
   * @example
   * ```ts
   * import { on, off } from "node:process";
   *
   * const handler = () => {};
   * on("custom", handler);
   * off("custom", handler);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function off(
    eventName: string | symbol,
    listener: (...args: any[]) => void,
  ): ProcessObject;
  /**
   * Synchronously emit process event `eventName` with `args`.
   *
   * @param eventName Event name or symbol.
   * @param args Arguments passed to listeners.
   * @returns `true` if any listeners ran, otherwise `false`.
   * @example
   * ```ts
   * import { on, emit } from "node:process";
   *
   * on("app:ready", (port) => console.log("listening on", port));
   * emit("app:ready", 3000);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function emit(eventName: string | symbol, ...args: any[]): boolean;
  /**
   * Alias for `on(eventName, listener)`.
   *
   * @param eventName Event name or symbol.
   * @param listener Callback invoked when `eventName` is emitted.
   * @returns The `process` object for chaining.
   * @example
   * ```ts
   * import { addListener } from "node:process";
   *
   * addListener("unhandledRejection", (reason) => {
   *   console.error(reason);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function addListener(
    eventName: string | symbol,
    listener: (...args: any[]) => void,
  ): ProcessObject;
  /**
   * Alias for `off(eventName, listener)`.
   *
   * @param eventName Event name or symbol.
   * @param listener Listener function to remove.
   * @returns The `process` object for chaining.
   * @example
   * ```ts
   * import { addListener, removeListener } from "node:process";
   *
   * const fn = () => {};
   * addListener("custom", fn);
   * removeListener("custom", fn);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function removeListener(
    eventName: string | symbol,
    listener: (...args: any[]) => void,
  ): ProcessObject;
  /**
   * Remove all listeners, or all listeners for `eventName`, from `process`.
   *
   * @param eventName Optional event name or symbol.
   * @returns The `process` object for chaining.
   * @example
   * ```ts
   * import { on, removeAllListeners } from "node:process";
   *
   * on("custom", () => {});
   * removeAllListeners("custom");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function removeAllListeners(eventName?: string | symbol): ProcessObject;
  /**
   * Return a copy of the array of listeners for `eventName` on `process`.
   *
   * @param eventName Event name or symbol.
   * @returns Array of registered listener functions.
   * @example
   * ```ts
   * import { on, listeners } from "node:process";
   *
   * on("custom", () => {});
   * console.log(listeners("custom").length);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function listeners(eventName: string | symbol): Array<(...args: any[]) => void>;
  /**
   * Return the number of listeners registered for `eventName` on `process`.
   *
   * @param eventName Event name or symbol.
   * @param listener Optional specific listener to count.
   * @returns Number of matching listeners.
   * @example
   * ```ts
   * import { on, listenerCount } from "node:process";
   *
   * on("custom", () => {});
   * console.log(listenerCount("custom")); // 1
   * ```
   * @since 0.0.0-alpha.2
   */
  export function listenerCount(
    eventName: string | symbol,
    listener?: (...args: any[]) => void,
  ): number;
  /**
   * Prepend a listener for process event `eventName`.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { prependListener } from "node:process";
   *
   * prependListener("exit", () => {});
   * ```
   */
  export function prependListener(
    eventName: string | symbol,
    listener: (...args: any[]) => void,
  ): ProcessObject;
  /**
   * Prepend a one-time listener for process event `eventName`.
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { prependOnceListener } from "node:process";
   *
   * prependOnceListener("exit", () => {});
   * ```
   */
  export function prependOnceListener(
    eventName: string | symbol,
    listener: (...args: any[]) => void,
  ): ProcessObject;
  /**
   * Return the raw listener list for `eventName` (including `once` wrappers).
   *
   * @since 0.0.0-alpha.24
      * @example
   * ```ts
   * import { rawListeners } from "node:process";
   *
   * console.log(rawListeners("exit").length);
   * ```
   */
  export function rawListeners(eventName: string | symbol): Array<(...args: any[]) => void>;

  /**
   * Compatibility boolean flag set by {@link setSourceMapsEnabled}.
   *
   * Tracks boolean state only; VaelJS performs no runtime source-map stack
   * trace rewriting when toggled.
   *
   * @since 0.0.0-alpha.14
   */
  export const sourceMapsEnabled: boolean;

  /**
   * Set the compatibility boolean flag returned by `process.sourceMapsEnabled`.
   *
   * Updates the boolean state only; no runtime source-map stack trace rewriting
   * is performed.
   *
   * @param enabled Boolean flag controlling `process.sourceMapsEnabled`.
   * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `enabled` is not a boolean.
   * @example
   * ```ts
   * import process from "node:process";
   *
   * process.setSourceMapsEnabled(true);
   * console.log(process.sourceMapsEnabled);
   * ```
   * @since 0.0.0-alpha.14
   */
  export function setSourceMapsEnabled(enabled: boolean): void;

  /**
   * Options accepted by {@link emitWarning}.
   *
   * @since 0.0.0-alpha.14
   */
  export interface ProcessWarningOptions {
    /** Warning constructor/name string (defaults to `"Warning"`). @since 0.0.0-alpha.14 */
    type?: string;
    /** Optional warning identifier code. @since 0.0.0-alpha.14 */
    code?: string;
    /** Optional multi-line explanation appended to stderr output. @since 0.0.0-alpha.14 */
    detail?: string;
    /** Function frame omitted from stack trace capture. @since 0.0.0-alpha.14 */
    ctor?: (...args: any[]) => any;
  }

  /**
   * Emit a custom or deprecation warning asynchronously via `'warning'` listeners
   * on `process` and write formatted warning output to `stderr`.
   *
   * Deprecation warnings (`name === "DeprecationWarning"`) are suppressed when
   * `process.noDeprecation` is truthy. Otherwise, installing `'warning'`
   * listeners does not suppress the default `stderr` output.
   *
   * @param warning Warning message or `Error` instance.
   * @param typeOrOptions Warning type string or options object.
   * @param code Optional warning code or stack-cutoff constructor when `typeOrOptions` is a string.
   * @param ctor Optional function frame omitted from the captured warning stack trace.
   * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `warning` or option fields have invalid types.
   * @example
   * ```ts
   * import process from "node:process";
   *
   * process.emitWarning("Legacy API used", { type: "DeprecationWarning", code: "DEP0001" });
   * ```
   * @since 0.0.0-alpha.14
   */
  export function emitWarning(
    warning: string | Error,
    typeOrOptions?: string | ProcessWarningOptions,
    code?: string | ((...args: any[]) => any),
    ctor?: (...args: any[]) => any,
  ): void;

  /**
   * Load a trusted native `.node` addon into `module.exports`.
   *
   * Only available on V8 builds compiled with the opt-in `native-addons`
   * Cargo feature and run with `--allow-native`; a build without the feature
   * throws `ERR_NATIVE_NOT_BUILT`, and `vjs-lite` throws
   * `ERR_NATIVE_UNSUPPORTED_ENGINE`. Native addons run with full process
   * authority and must never be loaded from untrusted code.
   *
   * @param module Module object (or a `new Module()` record) whose `exports`
   * the addon initializes.
   * @param filename Local addon filename.
   * @param flags Accepted for Node parity and ignored: VaelJS always loads
   * with `RTLD_NOW` semantics through its verified-image loader. A
   * non-number flags value throws `ERR_INVALID_ARG_TYPE`.
   * @throws {Error} `ERR_NATIVE_NOT_BUILT` without the `native-addons` feature, `ERR_NATIVE_DENIED` without `--allow-native`, or `ERR_NATIVE_UNSUPPORTED_ENGINE` on Lite.
   * @example
   * ```ts
   * import process from "node:process";
   *
   * const mod = { exports: {} };
   * process.dlopen(mod, "./addon.node");
   * ```
   * @since 0.0.0-alpha.17
   */
  export function dlopen(
    module: { exports: unknown },
    filename: string,
    flags?: number,
  ): void;

  /**
   * Default export mirroring `node:process` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: ProcessObject;
  /**
   * Default export object providing the `node:process` API.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
