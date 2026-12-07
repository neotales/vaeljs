/**
 * Persistent Windows User (`HKCU\Environment`) and Machine
 * (`HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment`)
 * environment management and `WM_SETTINGCHANGE` broadcast notifications.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). On non-Windows hosts,
 * `isAvailable()` returns `false` and Registry-backed operations reject/throw
 * with `code: "VAEL_UNSUPPORTED_PLATFORM"`. Automatically uses `REG_EXPAND_SZ`
 * for `Path` and values containing `%VAR%` references. Installs no globals.
 *
 * @example
 * ```ts
 * import { appendPath, broadcastChange, isAvailable, set } from "vael:win32/env";
 *
 * if (isAvailable()) {
 *   await set("user", "VAEL_HOME", "%USERPROFILE%\\.vael");
 *   await appendPath("user", "%USERPROFILE%\\.vael\\bin");
 *   await broadcastChange(3000);
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:win32/env" {
  /**
   * Persistent Windows Registry environment scope.
   *
   * - `"user"` targets `HKCU\Environment`
   * - `"machine"` targets `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment`
   *
   * @since 0.0.0-alpha.8
   */
  export type EnvScope = "user" | "machine";

  /**
   * Return `true` when running on Windows where persistent Registry environment
   * APIs are available.
   *
   * @returns `true` on Windows, `false` otherwise.
   * @example
   * ```ts
   * import { isAvailable } from "vael:win32/env";
   *
   * console.log(isAvailable());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously read a persistent environment variable from `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param name Variable name.
   * @returns Stored value, or `null` if unset.
   * @throws {TypeError} if `scope` or `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, variable name, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { get } from "vael:win32/env";
   *
   * console.log(await get("user", "VAEL_HOME"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function get(scope: EnvScope, name: string): Promise<string | null>;

  /**
   * Synchronously read a persistent environment variable from `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param name Variable name.
   * @returns Stored value, or `null` if unset.
   * @throws {TypeError} if `scope` or `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, variable name, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { getSync } from "vael:win32/env";
   *
   * console.log(getSync("machine", "Path"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getSync(scope: EnvScope, name: string): string | null;

  /**
   * Asynchronously persist an environment variable in `scope`, automatically
   * choosing `REG_EXPAND_SZ` for `Path` or values containing `%VAR%`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param name Variable name.
   * @param value Variable value.
   * @throws {TypeError} if `scope`, `name`, or `value` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, variable name, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { set } from "vael:win32/env";
   *
   * await set("user", "VAEL_MODE", "production");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function set(scope: EnvScope, name: string, value: string): Promise<void>;

  /**
   * Synchronously persist an environment variable in `scope`, automatically
   * choosing `REG_EXPAND_SZ` for `Path` or values containing `%VAR%`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param name Variable name.
   * @param value Variable value.
   * @throws {TypeError} if `scope`, `name`, or `value` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, variable name, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { setSync } from "vael:win32/env";
   *
   * setSync("user", "VAEL_HOME", "%USERPROFILE%\\.vael");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setSync(scope: EnvScope, name: string, value: string): void;

  /**
   * Asynchronously persist an environment variable explicitly as `REG_EXPAND_SZ`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param name Variable name.
   * @param value Variable value (may include `%VAR%` references).
   * @throws {TypeError} if `scope`, `name`, or `value` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, variable name, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { setExpand } from "vael:win32/env";
   *
   * await setExpand("user", "TOOLS_DIR", "%LOCALAPPDATA%\\Tools");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setExpand(scope: EnvScope, name: string, value: string): Promise<void>;

  /**
   * Synchronously persist an environment variable explicitly as `REG_EXPAND_SZ`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param name Variable name.
   * @param value Variable value (may include `%VAR%` references).
   * @throws {TypeError} if `scope`, `name`, or `value` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, variable name, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { setExpandSync } from "vael:win32/env";
   *
   * setExpandSync("user", "TOOLS_DIR", "%LOCALAPPDATA%\\Tools");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setExpandSync(scope: EnvScope, name: string, value: string): void;

  /**
   * Asynchronously remove a persistent environment variable from `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param name Variable name.
   * @returns `true` if deleted, `false` if it was not set.
   * @throws {TypeError} if `scope` or `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, variable name, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { remove } from "vael:win32/env";
   *
   * console.log(await remove("user", "VAEL_MODE"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function remove(scope: EnvScope, name: string): Promise<boolean>;

  /**
   * Synchronously remove a persistent environment variable from `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param name Variable name.
   * @returns `true` if deleted, `false` if it was not set.
   * @throws {TypeError} if `scope` or `name` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, variable name, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { removeSync } from "vael:win32/env";
   *
   * console.log(removeSync("user", "VAEL_MODE"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function removeSync(scope: EnvScope, name: string): boolean;

  /**
   * Asynchronously list all persistent string environment variables in `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @returns Frozen object mapping variable names to values.
   * @throws {TypeError} if `scope` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { list } from "vael:win32/env";
   *
   * const vars = await list("user");
   * console.log(Object.keys(vars));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function list(scope: EnvScope): Promise<Readonly<Record<string, string>>>;

  /**
   * Synchronously list all persistent string environment variables in `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @returns Frozen object mapping variable names to values.
   * @throws {TypeError} if `scope` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { listSync } from "vael:win32/env";
   *
   * console.log(Object.keys(listSync("user")).length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listSync(scope: EnvScope): Readonly<Record<string, string>>;

  /**
   * Asynchronously read the persistent `Path` entries from `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @returns Ordered array of non-empty `Path` entries.
   * @throws {TypeError} if `scope` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { getPath } from "vael:win32/env";
   *
   * console.log(await getPath("user"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getPath(scope: EnvScope): Promise<readonly string[]>;

  /**
   * Synchronously read the persistent `Path` entries from `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @returns Ordered array of non-empty `Path` entries.
   * @throws {TypeError} if `scope` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { getPathSync } from "vael:win32/env";
   *
   * console.log(getPathSync("machine"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getPathSync(scope: EnvScope): readonly string[];

  /**
   * Asynchronously append `entry` to persistent `Path` in `scope` with
   * case-insensitive deduplication.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param entry Directory entry to append.
   * @returns Updated `Path` entry list.
   * @throws {TypeError} if `scope` or `entry` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, entry, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { appendPath } from "vael:win32/env";
   *
   * const updated = await appendPath("user", "C:\\Tools\\bin");
   * console.log(updated);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function appendPath(scope: EnvScope, entry: string): Promise<readonly string[]>;

  /**
   * Synchronously append `entry` to persistent `Path` in `scope` with
   * case-insensitive deduplication.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param entry Directory entry to append.
   * @returns Updated `Path` entry list.
   * @throws {TypeError} if `scope` or `entry` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, entry, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { appendPathSync } from "vael:win32/env";
   *
   * console.log(appendPathSync("user", "C:\\Tools\\bin"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function appendPathSync(scope: EnvScope, entry: string): readonly string[];

  /**
   * Asynchronously prepend `entry` to persistent `Path` in `scope` with
   * case-insensitive deduplication.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param entry Directory entry to prepend.
   * @returns Updated `Path` entry list.
   * @throws {TypeError} if `scope` or `entry` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, entry, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { prependPath } from "vael:win32/env";
   *
   * const updated = await prependPath("user", "C:\\Vael\\bin");
   * console.log(updated[0]);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function prependPath(scope: EnvScope, entry: string): Promise<readonly string[]>;

  /**
   * Synchronously prepend `entry` to persistent `Path` in `scope` with
   * case-insensitive deduplication.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param entry Directory entry to prepend.
   * @returns Updated `Path` entry list.
   * @throws {TypeError} if `scope` or `entry` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, entry, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { prependPathSync } from "vael:win32/env";
   *
   * console.log(prependPathSync("user", "C:\\Vael\\bin"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function prependPathSync(scope: EnvScope, entry: string): readonly string[];

  /**
   * Asynchronously remove `entry` (case-insensitively) from persistent `Path`
   * in `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param entry Directory entry to remove.
   * @returns Updated `Path` entry list.
   * @throws {TypeError} if `scope` or `entry` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, entry, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { removePath } from "vael:win32/env";
   *
   * const updated = await removePath("user", "C:\\Tools\\bin");
   * console.log(updated);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function removePath(scope: EnvScope, entry: string): Promise<readonly string[]>;

  /**
   * Synchronously remove `entry` (case-insensitively) from persistent `Path`
   * in `scope`.
   *
   * @param scope Target scope (`"user"` or `"machine"`).
   * @param entry Directory entry to remove.
   * @returns Updated `Path` entry list.
   * @throws {TypeError} if `scope` or `entry` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid scope, entry, or NUL bytes,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error (e.g. `"machine"` without elevation), or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { removePathSync } from "vael:win32/env";
   *
   * console.log(removePathSync("user", "C:\\Tools\\bin"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function removePathSync(scope: EnvScope, entry: string): readonly string[];

  /**
   * Asynchronously broadcast `WM_SETTINGCHANGE` (`"Environment"`) via
   * `SendMessageTimeoutW(..., SMTO_ABORTIFHUNG, timeoutMs, ...)`.
   *
   * @param timeoutMs Timeout in milliseconds (default: `5000`, clamped to `100..=60000`).
   * @throws {TypeError} if `timeoutMs` is provided and is not an integer number.
   * @throws {RangeError} if `timeoutMs` is negative or exceeds `u32` range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts or
   *   `"VAEL_WIN32_SYSTEM"` on `SendMessageTimeoutW` failure.
   * @example
   * ```ts
   * import { broadcastChange } from "vael:win32/env";
   *
   * await broadcastChange(5000);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function broadcastChange(timeoutMs?: number): Promise<void>;

  /**
   * Synchronously broadcast `WM_SETTINGCHANGE` (`"Environment"`) via
   * `SendMessageTimeoutW(..., SMTO_ABORTIFHUNG, timeoutMs, ...)`.
   *
   * @param timeoutMs Timeout in milliseconds (default: `5000`, clamped to `100..=60000`).
   * @throws {TypeError} if `timeoutMs` is provided and is not an integer number.
   * @throws {RangeError} if `timeoutMs` is negative or exceeds `u32` range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts or
   *   `"VAEL_WIN32_SYSTEM"` on `SendMessageTimeoutW` failure.
   * @example
   * ```ts
   * import { broadcastChangeSync } from "vael:win32/env";
   *
   * broadcastChangeSync(5000);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function broadcastChangeSync(timeoutMs?: number): void;
}
