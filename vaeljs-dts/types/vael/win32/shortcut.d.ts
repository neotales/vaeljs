/**
 * Windows `.lnk` shell shortcut creation and inspection via COM `IShellLinkW`
 * and `IPersistFile`.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). On non-Windows hosts,
 * `isAvailable()` returns `false` and shortcut operations reject/throw with
 * `code: "VAEL_UNSUPPORTED_PLATFORM"`. Installs no globals.
 *
 * @example
 * ```ts
 * import { create, isAvailable, read } from "vael:win32/shortcut";
 *
 * if (isAvailable()) {
 *   await create({
 *     lnkPath: "C:\\Users\\Public\\Desktop\\Vael.lnk",
 *     target: "C:\\Program Files\\Vael\\vjs.exe",
 *     arguments: "--help",
 *     description: "Launch VaelJS",
 *   });
 *   console.log(await read("C:\\Users\\Public\\Desktop\\Vael.lnk"));
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:win32/shortcut" {
  /**
   * Initial show state stored inside a `.lnk` shell shortcut.
   *
   * @since 0.0.0-alpha.8
   */
  export type ShortcutShowCmd =
    | "normal"
    | "maximized"
    | "minimized"
    | "minimized-active";

  /**
   * Options for creating or updating a `.lnk` shortcut via `create` / `createSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface CreateShortcutOptions {
    /**
     * Destination `.lnk` file path (must end with `.lnk`).
     *
     * @since 0.0.0-alpha.8
     */
    lnkPath: string;

    /**
     * Target executable, file, or folder path.
     *
     * @since 0.0.0-alpha.8
     */
    target: string;

    /**
     * Optional command-line arguments passed to `target`.
     *
     * @since 0.0.0-alpha.8
     */
    arguments?: string;

    /**
     * Optional working directory when launching `target`.
     *
     * @since 0.0.0-alpha.8
     */
    workingDir?: string;

    /**
     * Optional shortcut description / tooltip text.
     *
     * @since 0.0.0-alpha.8
     */
    description?: string;

    /**
     * Optional icon resource file path (`.exe`, `.dll`, or `.ico`).
     *
     * @since 0.0.0-alpha.8
     */
    iconLocation?: string;

    /**
     * Zero-based icon index inside `iconLocation` (default: `0`).
     *
     * @since 0.0.0-alpha.8
     */
    iconIndex?: number;

    /**
     * Packed Win32 hotkey word (`0` = none).
     *
     * @since 0.0.0-alpha.8
     */
    hotkey?: number;

    /**
     * Initial launch display state (default: `"normal"`).
     *
     * @since 0.0.0-alpha.8
     */
    showCmd?: ShortcutShowCmd;
  }

  /**
   * Parsed `.lnk` shortcut metadata returned by `read` / `readSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ShortcutInfo {
    /**
     * Path of the `.lnk` file that was inspected.
     *
     * @since 0.0.0-alpha.8
     */
    readonly path: string;

    /**
     * Target executable or file path.
     *
     * @since 0.0.0-alpha.8
     */
    readonly target: string;

    /**
     * Command-line arguments string.
     *
     * @since 0.0.0-alpha.8
     */
    readonly arguments: string;

    /**
     * Configured working directory.
     *
     * @since 0.0.0-alpha.8
     */
    readonly workingDir: string;

    /**
     * Configured description / tooltip text.
     *
     * @since 0.0.0-alpha.8
     */
    readonly description: string;

    /**
     * Configured icon resource path.
     *
     * @since 0.0.0-alpha.8
     */
    readonly iconLocation: string;

    /**
     * Icon index inside `iconLocation`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly iconIndex: number;

    /**
     * Packed Win32 hotkey word.
     *
     * @since 0.0.0-alpha.8
     */
    readonly hotkey: number;

    /**
     * Configured launch display state.
     *
     * @since 0.0.0-alpha.8
     */
    readonly showCmd: ShortcutShowCmd;
  }

  /**
   * Return `true` when running on Windows where Shell Link COM APIs are available.
   *
   * @returns `true` on Windows, `false` otherwise.
   * @example
   * ```ts
   * import { isAvailable } from "vael:win32/shortcut";
   *
   * console.log(isAvailable());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously create or overwrite a Windows `.lnk` shortcut.
   *
   * @param options Shortcut properties and destination `.lnk` path.
   * @throws {TypeError} if `options` is invalid or a `Proxy`.
   * @throws {RangeError} if `iconIndex` or `hotkey` is out of range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if `.lnk` path or target is invalid,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on COM `IShellLinkW` / `IPersistFile` failure.
   * @example
   * ```ts
   * import { create } from "vael:win32/shortcut";
   *
   * await create({
   *   lnkPath: "./App.lnk",
   *   target: "C:\\Windows\\notepad.exe",
   *   showCmd: "normal",
   * });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function create(options: CreateShortcutOptions): Promise<void>;

  /**
   * Synchronously create or overwrite a Windows `.lnk` shortcut.
   *
   * @param options Shortcut properties and destination `.lnk` path.
   * @throws {TypeError} if `options` is invalid or a `Proxy`.
   * @throws {RangeError} if `iconIndex` or `hotkey` is out of range.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if `.lnk` path or target is invalid,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on COM `IShellLinkW` / `IPersistFile` failure.
   * @example
   * ```ts
   * import { createSync } from "vael:win32/shortcut";
   *
   * createSync({ lnkPath: "./App.lnk", target: "C:\\Windows\\notepad.exe" });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function createSync(options: CreateShortcutOptions): void;

  /**
   * Asynchronously read properties from an existing Windows `.lnk` shortcut.
   *
   * @param lnkPath Path to the `.lnk` file.
   * @returns Parsed shortcut properties.
   * @throws {TypeError} if `lnkPath` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if `lnkPath` is invalid,
   *   `"VAEL_WIN32_NOT_FOUND"` if the shortcut file does not exist,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on COM `IPersistFile` / `IShellLinkW` failure.
   * @example
   * ```ts
   * import { read } from "vael:win32/shortcut";
   *
   * const info = await read("./App.lnk");
   * console.log(info.target, info.arguments);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function read(lnkPath: string): Promise<ShortcutInfo>;

  /**
   * Synchronously read properties from an existing Windows `.lnk` shortcut.
   *
   * @param lnkPath Path to the `.lnk` file.
   * @returns Parsed shortcut properties.
   * @throws {TypeError} if `lnkPath` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if `lnkPath` is invalid,
   *   `"VAEL_WIN32_NOT_FOUND"` if the shortcut file does not exist,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on COM `IPersistFile` / `IShellLinkW` failure.
   * @example
   * ```ts
   * import { readSync } from "vael:win32/shortcut";
   *
   * console.log(readSync("./App.lnk").target);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function readSync(lnkPath: string): ShortcutInfo;
}
