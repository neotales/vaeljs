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
  export const argv: readonly string[];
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
   * `node:async_hooks` is the module on `vjs` and `undefined` on `vjs-lite`.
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
   * Uses `process.exitCode` (default `0`) when `code` is `undefined`. Never returns.
   *
   * @param code Optional integer exit status code.
   * @throws {TypeError} when `code` is provided and is not a finite number.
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
   * Exit code to use when the process exits normally.
   *
   * Setting a non-finite number throws a `TypeError`.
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
    /** VaelJS version. */
    vjs: string;
    /** V8 version on the `vjs` runtime. */
    v8?: string;
    /** QuickJS version on the `vjs-lite` runtime. */
    quickjs?: string;
    [key: string]: string | undefined;
  }

  /**
   * Runtime component version map (includes `node` and engine keys such as
   * `vjs`/`v8` or `vaeljs`/`quickjs`).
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
    /** Terminal column width when `isTTY` is `true`. @since 0.0.0-alpha.2 */
    readonly columns?: number;
    /** Terminal row height when `isTTY` is `true`. @since 0.0.0-alpha.2 */
    readonly rows?: number;
    /**
     * Write string or byte data to the stream.
     *
     * @param chunk String or byte view to write.
     * @param callback Optional completion callback.
     * @returns `true` if flushed immediately, `false` under backpressure.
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
     * @returns `true` if flushed immediately, `false` under backpressure.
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
   * @param flags Unsupported; passing flags throws `ERR_INVALID_ARG_VALUE`.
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
