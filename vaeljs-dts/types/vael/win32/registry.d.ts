/**
 * Win32 Registry (`advapi32.dll`) read, write, enumeration, and WOW64 view
 * management.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). On non-Windows hosts,
 * `isAvailable()` returns `false` and Registry operations reject/throw with
 * `code: "VAEL_UNSUPPORTED_PLATFORM"` (except pure `parseRegistryPath`).
 * Installs no globals.
 *
 * @example
 * ```ts
 * import { getValue, isAvailable, parseRegistryPath, setValue } from "vael:win32/registry";
 *
 * const parsed = parseRegistryPath("HKCU\\Software\\Vael\\Demo");
 * if (isAvailable()) {
 *   await setValue(parsed.root, parsed.subkey, "Mode", { type: "sz", value: "fast" });
 *   console.log(await getValue(parsed.root, parsed.subkey, "Mode"));
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:win32/registry" {
  /**
   * Predefined Windows Registry root hive names.
   *
   * @since 0.0.0-alpha.8
   */
  export type RootKey = "HKCR" | "HKCU" | "HKLM" | "HKU" | "HKPD" | "HKCC";

  /**
   * WOW64 registry redirection view selector.
   *
   * @since 0.0.0-alpha.8
   */
  export type Wow64View = "default" | "64" | "32";

  /**
   * Win32 registry value type tag.
   *
   * @since 0.0.0-alpha.8
   */
  export type RegValueType =
    | "sz"
    | "expand-sz"
    | "multi-sz"
    | "binary"
    | "dword"
    | "qword"
    | "raw";

  /**
   * Discriminated typed registry value payload.
   *
   * @since 0.0.0-alpha.8
   */
  export type RegValue =
    | { readonly type: "sz"; readonly value: string }
    | { readonly type: "expand-sz"; readonly value: string }
    | { readonly type: "multi-sz"; readonly value: readonly string[] }
    | { readonly type: "binary"; readonly value: Uint8Array }
    | { readonly type: "dword"; readonly value: number }
    | { readonly type: "qword"; readonly value: bigint }
    // Unrecognized `REG_*` types are preserved verbatim: writing a
    // `raw` value back restores the original `REG_VALUE_TYPE`
    // instead of mutating e.g. `REG_LINK` into `REG_BINARY`.
    | {
        readonly type: "raw";
        readonly rawType: number;
        readonly value: Uint8Array;
      };

  /**
   * Parsed `(root, subkey)` registry path components returned by `parseRegistryPath`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ParsedRegistryPath {
    /**
     * Normalized root hive name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly root: RootKey;

    /**
     * Subkey path relative to `root` (`""` for the root hive itself).
     *
     * @since 0.0.0-alpha.8
     */
    readonly subkey: string;
  }

  /**
   * Access rights mask for opening or creating registry keys (`openKey` / `createKey`).
   *
   * @since 0.0.0-alpha.8
   */
  export type RegistryRights = "read" | "write" | "all-access" | number;

  /**
   * Options selecting WOW64 registry redirection view.
   *
   * @since 0.0.0-alpha.8
   */
  export interface RegistryOptions {
    /**
     * WOW64 registry view (`"default"`, `"64"`, or `"32"`).
     *
     * @since 0.0.0-alpha.8
     */
    view?: Wow64View;
  }

  /**
   * Options for opening or creating a `RegistryKey` handle.
   *
   * Defaults differ per operation: `openKey` defaults to `"read"`,
   * while `createKey` defaults to `"write"` (a read-only handle
   * cannot `setValue` or create subkeys, which defeats creating).
   *
   * @since 0.0.0-alpha.8
   */
  export interface OpenKeyOptions extends RegistryOptions {
    /**
     * Requested registry access rights (`"read"`, `"write"`, `"all-access"`, or raw `REGSAM`).
     *
     * @since 0.0.0-alpha.8
     */
    rights?: RegistryRights;
  }

  /**
   * Disposable handle to an open Win32 Registry key (`RegCloseKey` on `close()` or
   * `[Symbol.dispose]()`).
   *
   * @since 0.0.0-alpha.8
   */
  export interface RegistryKey {
    /**
     * Whether `close()` or `[Symbol.dispose]()` has already closed this handle.
     *
     * @since 0.0.0-alpha.8
     */
    readonly closed: boolean;

    /**
     * Asynchronously read a typed value from this open key (`null` if missing).
     *
     * @param name Value name, or `null`/`undefined` for `(Default)`.
     * @returns Typed value, or `null` if missing.
     * @throws {TypeError} if `name` is not a string, `null`, or `undefined`.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed or `name` contains NUL,
     *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
     *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if value exceeds 16 MiB, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKey } from "vael:win32/registry";
     *
     * using key = await openKey("HKCU", "Environment");
     * console.log(await key.getValue("Path"));
     * ```
     * @since 0.0.0-alpha.8
     */
    getValue(name?: string | null): Promise<RegValue | null>;

    /**
     * Synchronously read a typed value from this open key (`null` if missing).
     *
     * @param name Value name, or `null`/`undefined` for `(Default)`.
     * @returns Typed value, or `null` if missing.
     * @throws {TypeError} if `name` is not a string, `null`, or `undefined`.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed or `name` contains NUL,
     *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
     *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if value exceeds 16 MiB, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKeySync } from "vael:win32/registry";
     *
     * using key = openKeySync("HKCU", "Environment");
     * console.log(key.getValueSync("Path"));
     * ```
     * @since 0.0.0-alpha.8
     */
    getValueSync(name?: string | null): RegValue | null;

    /**
     * Asynchronously write a typed value onto this open key.
     *
     * @param name Value name, or `null`/`undefined` for `(Default)`.
     * @param value Typed registry value payload.
     * @throws {TypeError} if arguments or `value` are invalid or a `Proxy`.
     * @throws {RangeError} if `dword` or `qword` numeric bounds are exceeded.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed or input contains NUL,
     *   `"VAEL_WIN32_ACCESS_DENIED"` if opened without write access, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { createKey } from "vael:win32/registry";
     *
     * const { key } = await createKey("HKCU", "Software\\Vael\\Demo", { rights: "write" });
     * await key.setValue("Mode", { type: "sz", value: "fast" });
     * key.close();
     * ```
     * @since 0.0.0-alpha.8
     */
    setValue(name: string | null | undefined, value: RegValue): Promise<void>;

    /**
     * Synchronously write a typed value onto this open key.
     *
     * @param name Value name, or `null`/`undefined` for `(Default)`.
     * @param value Typed registry value payload.
     * @throws {TypeError} if arguments or `value` are invalid or a `Proxy`.
     * @throws {RangeError} if `dword` or `qword` numeric bounds are exceeded.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed or input contains NUL,
     *   `"VAEL_WIN32_ACCESS_DENIED"` if opened without write access, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { createKeySync } from "vael:win32/registry";
     *
     * const { key } = createKeySync("HKCU", "Software\\Vael\\Demo", { rights: "write" });
     * key.setValueSync("Port", { type: "dword", value: 8080 });
     * key.close();
     * ```
     * @since 0.0.0-alpha.8
     */
    setValueSync(name: string | null | undefined, value: RegValue): void;

    /**
     * Asynchronously delete a named value from this open key.
     *
     * @param name Value name, or `null`/`undefined` for `(Default)`.
     * @returns `true` if deleted, `false` if absent.
     * @throws {TypeError} if `name` is not a string, `null`, or `undefined`.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed or `name` contains NUL,
     *   `"VAEL_WIN32_ACCESS_DENIED"` if opened without write access, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKey } from "vael:win32/registry";
     *
     * using key = await openKey("HKCU", "Software\\Vael\\Demo", { rights: "write" });
     * console.log(await key.deleteValue("Mode"));
     * ```
     * @since 0.0.0-alpha.8
     */
    deleteValue(name?: string | null): Promise<boolean>;

    /**
     * Synchronously delete a named value from this open key.
     *
     * @param name Value name, or `null`/`undefined` for `(Default)`.
     * @returns `true` if deleted, `false` if absent.
     * @throws {TypeError} if `name` is not a string, `null`, or `undefined`.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed or `name` contains NUL,
     *   `"VAEL_WIN32_ACCESS_DENIED"` if opened without write access, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKeySync } from "vael:win32/registry";
     *
     * using key = openKeySync("HKCU", "Software\\Vael\\Demo", { rights: "write" });
     * console.log(key.deleteValueSync("Port"));
     * ```
     * @since 0.0.0-alpha.8
     */
    deleteValueSync(name?: string | null): boolean;

    /**
     * Asynchronously enumerate immediate subkey names under this open key.
     *
     * @returns Array of immediate subkey names.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed,
     *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
     *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if subkey count exceeds limits, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKey } from "vael:win32/registry";
     *
     * using key = await openKey("HKCU", "Software");
     * console.log(await key.listKeys());
     * ```
     * @since 0.0.0-alpha.8
     */
    listKeys(): Promise<readonly string[]>;

    /**
     * Synchronously enumerate immediate subkey names under this open key.
     *
     * @returns Array of immediate subkey names.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed,
     *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
     *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if subkey count exceeds limits, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKeySync } from "vael:win32/registry";
     *
     * using key = openKeySync("HKCU", "Software");
     * console.log(key.listKeysSync());
     * ```
     * @since 0.0.0-alpha.8
     */
    listKeysSync(): readonly string[];

    /**
     * Asynchronously enumerate all values attached to this open key.
     *
     * @returns Array of named registry values.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed,
     *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
     *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if value count exceeds limits, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKey } from "vael:win32/registry";
     *
     * using key = await openKey("HKCU", "Environment");
     * console.log(await key.listValues());
     * ```
     * @since 0.0.0-alpha.8
     */
    listValues(): Promise<readonly NamedRegValue[]>;

    /**
     * Synchronously enumerate all values attached to this open key.
     *
     * @returns Array of named registry values.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed,
     *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
     *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if value count exceeds limits, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKeySync } from "vael:win32/registry";
     *
     * using key = openKeySync("HKCU", "Environment");
     * console.log(key.listValuesSync().length);
     * ```
     * @since 0.0.0-alpha.8
     */
    listValuesSync(): readonly NamedRegValue[];

    /**
     * Asynchronously query subkey/value counts and metadata for this open key.
     *
     * @returns Key statistics descriptor.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed,
     *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKey } from "vael:win32/registry";
     *
     * using key = await openKey("HKCU", "Environment");
     * console.log(await key.stat());
     * ```
     * @since 0.0.0-alpha.8
     */
    stat(): Promise<KeyStat>;

    /**
     * Synchronously query subkey/value counts and metadata for this open key.
     *
     * @returns Key statistics descriptor.
     * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
     *   `"VAEL_WIN32_INVALID_ARGUMENT"` if the key is closed,
     *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
     *   `"VAEL_WIN32_SYSTEM"` on Win32 failure.
     * @example
     * ```ts
     * import { openKeySync } from "vael:win32/registry";
     *
     * using key = openKeySync("HKCU", "Environment");
     * console.log(key.statSync().valueCount);
     * ```
     * @since 0.0.0-alpha.8
     */
    statSync(): KeyStat;

    /**
     * Close the underlying `HKEY` handle immediately. Safe to call multiple times.
     *
     * @example
     * ```ts
     * import { openKeySync } from "vael:win32/registry";
     *
     * const key = openKeySync("HKCU", "Environment");
     * key.close();
     * ```
     * @since 0.0.0-alpha.8
     */
    close(): void;

    /**
     * Dispose this handle via `using`, closing the underlying `HKEY`.
     *
     * @example
     * ```ts
     * import { openKeySync } from "vael:win32/registry";
     *
     * using key = openKeySync("HKCU", "Environment");
     * console.log(key.closed);
     * ```
     * @since 0.0.0-alpha.8
     */
    [Symbol.dispose](): void;
  }

  /**
   * Result returned by `createKey` / `createKeySync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface CreateKeyResult {
    /**
     * Disposable handle to the created or opened registry key.
     *
     * @since 0.0.0-alpha.8
     */
    readonly key: RegistryKey;

    /**
     * `true` if a new key was created, `false` if an existing key was opened.
     *
     * @since 0.0.0-alpha.8
     */
    readonly created: boolean;
  }

  /**
   * Key metadata returned by `statKey` / `statKeySync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface KeyStat {
    /**
     * Number of immediate subkeys.
     *
     * @since 0.0.0-alpha.8
     */
    readonly subkeyCount: number;

    /**
     * Number of values attached to the key.
     *
     * @since 0.0.0-alpha.8
     */
    readonly valueCount: number;

    /**
     * Longest subkey name length in UTF-16 code units.
     *
     * @since 0.0.0-alpha.8
     */
    readonly maxSubkeyLen: number;

    /**
     * Longest value name length in UTF-16 code units.
     *
     * @since 0.0.0-alpha.8
     */
    readonly maxValueNameLen: number;

    /**
     * Longest value payload length in bytes.
     *
     * @since 0.0.0-alpha.8
     */
    readonly maxValueLen: number;

    /**
     * Last write timestamp in Unix epoch milliseconds, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly lastWrittenUnixMs: number | null;
  }

  /**
   * Named value entry returned by `listValues` / `listValuesSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface NamedRegValue {
    /**
     * Value name (`""` for the `(Default)` value).
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Typed registry value payload.
     *
     * @since 0.0.0-alpha.8
     */
    readonly data: RegValue;
  }

  /**
   * Return `true` when running on Windows where Win32 Registry APIs are available.
   *
   * @returns `true` on Windows, `false` otherwise.
   * @example
   * ```ts
   * import { isAvailable } from "vael:win32/registry";
   *
   * console.log(isAvailable());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Parse a full registry path such as `"HKLM\\Software\\Vael"` or
   * `"HKEY_CURRENT_USER\\Environment"` into `{ root, subkey }`. Pure and
   * available on all platforms.
   *
   * @param path Full registry path beginning with a root hive.
   * @returns Parsed `{ root, subkey }` pair.
   * @throws {TypeError} if `path` is not a string.
   * @throws {Error} with `code: "VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive or malformed path syntax.
   * @example
   * ```ts
   * import { parseRegistryPath } from "vael:win32/registry";
   *
   * const parsed = parseRegistryPath("HKEY_LOCAL_MACHINE\\Software\\Vael");
   * console.log(parsed.root, parsed.subkey);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function parseRegistryPath(path: string): ParsedRegistryPath;

  /**
   * Asynchronously read a typed registry value (`null` if key or value is absent).
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param name Value name, or `null`/`undefined` for `(Default)`.
   * @param options Optional WOW64 view selector.
   * @returns Typed value, or `null` if missing.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { getValue } from "vael:win32/registry";
   *
   * const val = await getValue("HKLM", "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "ProductName");
   * console.log(val);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getValue(
    root: RootKey,
    subkey: string,
    name?: string | null,
    options?: RegistryOptions,
  ): Promise<RegValue | null>;

  /**
   * Synchronously read a typed registry value (`null` if key or value is absent).
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param name Value name, or `null`/`undefined` for `(Default)`.
   * @param options Optional WOW64 view selector.
   * @returns Typed value, or `null` if missing.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { getValueSync } from "vael:win32/registry";
   *
   * const val = getValueSync("HKCU", "Environment", "Path");
   * console.log(val?.type);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getValueSync(
    root: RootKey,
    subkey: string,
    name?: string | null,
    options?: RegistryOptions,
  ): RegValue | null;

  /**
   * Asynchronously create/open `subkey` and write a typed registry value.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param name Value name, or `null`/`undefined` for `(Default)`.
   * @param value Typed value payload.
   * @param options Optional WOW64 view selector.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {RangeError} if `dword` or `qword` numeric bounds or `rights` mask are out of range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { setValue } from "vael:win32/registry";
   *
   * await setValue("HKCU", "Software\\Vael\\Demo", "Port", { type: "dword", value: 8080 });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setValue(
    root: RootKey,
    subkey: string,
    name: string | null | undefined,
    value: RegValue,
    options?: RegistryOptions,
  ): Promise<void>;

  /**
   * Synchronously create/open `subkey` and write a typed registry value.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param name Value name, or `null`/`undefined` for `(Default)`.
   * @param value Typed value payload.
   * @param options Optional WOW64 view selector.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {RangeError} if `dword` or `qword` numeric bounds or `rights` mask are out of range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { setValueSync } from "vael:win32/registry";
   *
   * setValueSync("HKCU", "Software\\Vael\\Demo", "Label", { type: "sz", value: "alpha" });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setValueSync(
    root: RootKey,
    subkey: string,
    name: string | null | undefined,
    value: RegValue,
    options?: RegistryOptions,
  ): void;

  /**
   * Asynchronously delete a named value from `subkey`.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param name Value name, or `null`/`undefined` for `(Default)`.
   * @param options Optional WOW64 view selector.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { deleteValue } from "vael:win32/registry";
   *
   * console.log(await deleteValue("HKCU", "Software\\Vael\\Demo", "Port"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteValue(
    root: RootKey,
    subkey: string,
    name?: string | null,
    options?: RegistryOptions,
  ): Promise<boolean>;

  /**
   * Synchronously delete a named value from `subkey`.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param name Value name, or `null`/`undefined` for `(Default)`.
   * @param options Optional WOW64 view selector.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { deleteValueSync } from "vael:win32/registry";
   *
   * console.log(deleteValueSync("HKCU", "Software\\Vael\\Demo", "Label"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteValueSync(
    root: RootKey,
    subkey: string,
    name?: string | null,
    options?: RegistryOptions,
  ): boolean;

  /**
   * Asynchronously delete an empty registry subkey.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { deleteKey } from "vael:win32/registry";
   *
   * await deleteKey("HKCU", "Software\\Vael\\Demo");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteKey(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): Promise<boolean>;

  /**
   * Synchronously delete an empty registry subkey.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { deleteKeySync } from "vael:win32/registry";
   *
   * deleteKeySync("HKCU", "Software\\Vael\\Demo");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteKeySync(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): boolean;

  /**
   * Asynchronously delete a registry subkey and all descendants recursively.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { deleteTree } from "vael:win32/registry";
   *
   * await deleteTree("HKCU", "Software\\Vael");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteTree(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): Promise<boolean>;

  /**
   * Synchronously delete a registry subkey and all descendants recursively.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { deleteTreeSync } from "vael:win32/registry";
   *
   * deleteTreeSync("HKCU", "Software\\Vael");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteTreeSync(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): boolean;

  /**
   * Asynchronously list immediate subkey names under `subkey`.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns Array of immediate subkey names.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { listKeys } from "vael:win32/registry";
   *
   * console.log(await listKeys("HKCU", "Software"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listKeys(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): Promise<readonly string[]>;

  /**
   * Synchronously list immediate subkey names under `subkey`.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns Array of immediate subkey names.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { listKeysSync } from "vael:win32/registry";
   *
   * console.log(listKeysSync("HKCU", "Software"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listKeysSync(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): readonly string[];

  /**
   * Asynchronously enumerate all values attached to `subkey`.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns Array of named registry values.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { listValues } from "vael:win32/registry";
   *
   * const vals = await listValues("HKCU", "Environment");
   * console.log(vals.map((v) => v.name));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listValues(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): Promise<readonly NamedRegValue[]>;

  /**
   * Synchronously enumerate all values attached to `subkey`.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns Array of named registry values.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { listValuesSync } from "vael:win32/registry";
   *
   * console.log(listValuesSync("HKCU", "Environment").length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listValuesSync(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): readonly NamedRegValue[];

  /**
   * Asynchronously query subkey/value counts and metadata for `subkey`.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns Key statistics descriptor.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { statKey } from "vael:win32/registry";
   *
   * console.log(await statKey("HKCU", "Environment"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function statKey(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): Promise<KeyStat>;

  /**
   * Synchronously query subkey/value counts and metadata for `subkey`.
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional WOW64 view selector.
   * @returns Key statistics descriptor.
   * @throws {TypeError} if argument types are invalid or an options/value object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive, subkey, or value payload,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist (for key-opening calls),
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if payload or enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { statKeySync } from "vael:win32/registry";
   *
   * console.log(statKeySync("HKCU", "Environment").valueCount);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function statKeySync(
    root: RootKey,
    subkey: string,
    options?: RegistryOptions,
  ): KeyStat;

  /**
   * Asynchronously open an existing Win32 Registry key handle (`RegistryKey`).
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional access rights and WOW64 view selector.
   * @returns Disposable `RegistryKey` handle.
   * @throws {TypeError} if argument types are invalid or `options` is a `Proxy`.
   * @throws {RangeError} if numeric `rights` mask is out of `u32` range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive or subkey,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { openKey } from "vael:win32/registry";
   *
   * using key = await openKey("HKCU", "Environment", { rights: "read" });
   * console.log(await key.stat());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function openKey(
    root: RootKey,
    subkey: string,
    options?: OpenKeyOptions,
  ): Promise<RegistryKey>;

  /**
   * Synchronously open an existing Win32 Registry key handle (`RegistryKey`).
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional access rights and WOW64 view selector.
   * @returns Disposable `RegistryKey` handle.
   * @throws {TypeError} if argument types are invalid or `options` is a `Proxy`.
   * @throws {RangeError} if numeric `rights` mask is out of `u32` range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive or subkey,
   *   `"VAEL_WIN32_NOT_FOUND"` if the key does not exist,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { openKeySync } from "vael:win32/registry";
   *
   * using key = openKeySync("HKCU", "Environment", { rights: "read" });
   * console.log(key.statSync().valueCount);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function openKeySync(
    root: RootKey,
    subkey: string,
    options?: OpenKeyOptions,
  ): RegistryKey;

  /**
   * Asynchronously create or open a Win32 Registry key handle (`RegistryKey`).
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional access rights and WOW64 view selector.
   * @returns Object containing `{ key, created }`.
   * @throws {TypeError} if argument types are invalid or `options` is a `Proxy`.
   * @throws {RangeError} if numeric `rights` mask is out of `u32` range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive or subkey,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { createKey } from "vael:win32/registry";
   *
   * const { key, created } = await createKey("HKCU", "Software\\Vael\\Demo", { rights: "write" });
   * console.log(created);
   * key.close();
   * ```
   * @since 0.0.0-alpha.8
   */
  export function createKey(
    root: RootKey,
    subkey: string,
    options?: OpenKeyOptions,
  ): Promise<CreateKeyResult>;

  /**
   * Synchronously create or open a Win32 Registry key handle (`RegistryKey`).
   *
   * @param root Predefined root hive.
   * @param subkey Subkey path under `root`.
   * @param options Optional access rights and WOW64 view selector.
   * @returns Object containing `{ key, created }`.
   * @throws {TypeError} if argument types are invalid or `options` is a `Proxy`.
   * @throws {RangeError} if numeric `rights` mask is out of `u32` range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid hive or subkey,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Registry failure.
   * @example
   * ```ts
   * import { createKeySync } from "vael:win32/registry";
   *
   * const { key, created } = createKeySync("HKCU", "Software\\Vael\\Demo", { rights: "write" });
   * console.log(created);
   * key.close();
   * ```
   * @since 0.0.0-alpha.8
   */
  export function createKeySync(
    root: RootKey,
    subkey: string,
    options?: OpenKeyOptions,
  ): CreateKeyResult;
}
