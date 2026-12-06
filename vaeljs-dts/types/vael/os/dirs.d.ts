/**
 * Cross-platform user directories, XDG Base Directory Specification paths, and
 * `.NET SpecialFolder` resolution.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Resolves standard platform directories on Linux (XDG Base Directory +
 * `user-dirs.dirs`), macOS (`~/Library/...`), and Windows (Known Folders and
 * environment fallbacks). Installs no globals.
 *
 * @example
 * ```ts
 * import { configDir, specialFolder, tempDir, xdgDirs } from "vael:os/dirs";
 *
 * console.log("Temp:", tempDir());
 * console.log("Config:", configDir());
 * console.log("Downloads:", specialFolder("Downloads"));
 * console.log("XDG:", xdgDirs().dataDirs);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:os/dirs" {
  /**
   * `.NET System.Environment.SpecialFolder` directory identifiers accepted by
   * `specialFolder()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type SpecialFolder =
    | "UserProfile"
    | "ApplicationData"
    | "LocalApplicationData"
    | "CommonApplicationData"
    | "Desktop"
    | "MyDocuments"
    | "Personal"
    | "Downloads"
    | "MyPictures"
    | "MyMusic"
    | "MyVideos"
    | "Templates"
    | "Fonts"
    | "ProgramFiles"
    | "ProgramFilesX86"
    | "System"
    | "Windows"
    | "Temp";

  /**
   * Frozen XDG Base Directory Specification paths returned by `xdgDirs()`.
   *
   * On Linux and Unix, relative paths in `XDG_*` variables are ignored and fall
   * back to XDG specification defaults (`$HOME/.config`, `$HOME/.local/share`,
   * `$HOME/.cache`, `$HOME/.local/state`, `["/usr/local/share", "/usr/share"]`,
   * `["/etc/xdg"]`, and `runtimeDir = null` unless `$XDG_RUNTIME_DIR` is a
   * valid absolute path).
   *
   * @since 0.0.0-alpha.2
   */
  export interface XdgDirs {
    /**
     * `$XDG_CONFIG_HOME` or `$HOME/.config` (platform fallback on non-Linux),
     * or `null` if unavailable.
     *
     * @since 0.0.0-alpha.2
     */
    readonly configHome: string | null;

    /**
     * `$XDG_DATA_HOME` or `$HOME/.local/share` (platform fallback on
     * non-Linux), or `null` if unavailable.
     *
     * @since 0.0.0-alpha.2
     */
    readonly dataHome: string | null;

    /**
     * `$XDG_CACHE_HOME` or `$HOME/.cache` (platform fallback on non-Linux), or
     * `null` if unavailable.
     *
     * @since 0.0.0-alpha.2
     */
    readonly cacheHome: string | null;

    /**
     * `$XDG_STATE_HOME` or `$HOME/.local/state` (or `null` when unavailable).
     *
     * @since 0.0.0-alpha.2
     */
    readonly stateHome: string | null;

    /**
     * `$XDG_RUNTIME_DIR` when set to a valid absolute path; otherwise `null`.
     *
     * @since 0.0.0-alpha.2
     */
    readonly runtimeDir: string | null;

    /**
     * Frozen preference-ordered array of base data directories parsed from
     * `$XDG_DATA_DIRS` (defaults to `["/usr/local/share", "/usr/share"]` on
     * Linux/Unix, `[]` on Windows).
     *
     * @since 0.0.0-alpha.2
     */
    readonly dataDirs: readonly string[];

    /**
     * Frozen preference-ordered array of base configuration directories parsed
     * from `$XDG_CONFIG_DIRS` (defaults to `["/etc/xdg"]` on Linux/Unix, `[]`
     * on Windows).
     *
     * @since 0.0.0-alpha.2
     */
    readonly configDirs: readonly string[];
  }

  /**
   * Return the current user's home directory, or `null` if unavailable.
   *
   * @returns Absolute home directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { homeDir } from "vael:os/dirs";
   *
   * console.log(homeDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function homeDir(): string | null;

  /**
   * Return the user's configuration directory (`$XDG_CONFIG_HOME` /
   * `~/.config` on Linux, `~/Library/Application Support` on macOS,
   * `%APPDATA%` on Windows), or `null` if unavailable.
   *
   * @returns Configuration directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { configDir } from "vael:os/dirs";
   *
   * console.log(configDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function configDir(): string | null;

  /**
   * Return the user's roaming data directory (`$XDG_DATA_HOME` /
   * `~/.local/share` on Linux, `~/Library/Application Support` on macOS,
   * `%APPDATA%` on Windows), or `null` if unavailable.
   *
   * @returns Data directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { dataDir } from "vael:os/dirs";
   *
   * console.log(dataDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function dataDir(): string | null;

  /**
   * Return the user's local (non-roaming) data directory (`$XDG_DATA_HOME` /
   * `~/.local/share` on Linux, `~/Library/Application Support` on macOS,
   * `%LOCALAPPDATA%` on Windows), or `null` if unavailable.
   *
   * @returns Local data directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { localDataDir } from "vael:os/dirs";
   *
   * console.log(localDataDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function localDataDir(): string | null;

  /**
   * Return the user's cache directory (`$XDG_CACHE_HOME` / `~/.cache` on
   * Linux, `~/Library/Caches` on macOS, `%LOCALAPPDATA%` on Windows), or
   * `null` if unavailable.
   *
   * @returns Cache directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { cacheDir } from "vael:os/dirs";
   *
   * console.log(cacheDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cacheDir(): string | null;

  /**
   * Return the user's state directory (`$XDG_STATE_HOME` / `~/.local/state`
   * on Linux, `null` on macOS and Windows).
   *
   * @returns State directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { stateDir } from "vael:os/dirs";
   *
   * console.log(stateDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function stateDir(): string | null;

  /**
   * Return the user's XDG runtime directory (`$XDG_RUNTIME_DIR` on Linux when
   * set to a valid absolute path; `null` otherwise).
   *
   * @returns Runtime directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { runtimeDir } from "vael:os/dirs";
   *
   * console.log(runtimeDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function runtimeDir(): string | null;

  /**
   * Return the host temporary files directory.
   *
   * @returns Non-empty temporary directory path.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { tempDir } from "vael:os/dirs";
   *
   * console.log(tempDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function tempDir(): string;

  /**
   * Return the user's Desktop directory, or `null` if unavailable.
   *
   * @returns Desktop directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { desktopDir } from "vael:os/dirs";
   *
   * console.log(desktopDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function desktopDir(): string | null;

  /**
   * Return the user's Documents directory, or `null` if unavailable.
   *
   * @returns Documents directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { documentsDir } from "vael:os/dirs";
   *
   * console.log(documentsDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function documentsDir(): string | null;

  /**
   * Return the user's Downloads directory, or `null` if unavailable.
   *
   * @returns Downloads directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { downloadsDir } from "vael:os/dirs";
   *
   * console.log(downloadsDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function downloadsDir(): string | null;

  /**
   * Return the user's Pictures directory, or `null` if unavailable.
   *
   * @returns Pictures directory path, or `null`.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { picturesDir } from "vael:os/dirs";
   *
   * console.log(picturesDir());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function picturesDir(): string | null;

  /**
   * Return the frozen `XdgDirs` snapshot of XDG Base Directory paths for the
   * current host.
   *
   * @returns Frozen `XdgDirs` object with frozen `dataDirs` and `configDirs` arrays.
   * @throws {TypeError} when any argument is supplied.
   * @example
   * ```ts
   * import { xdgDirs } from "vael:os/dirs";
   *
   * const xdg = xdgDirs();
   * console.log(xdg.configHome, xdg.dataDirs);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function xdgDirs(): XdgDirs;

  /**
   * Resolve a `.NET System.Environment.SpecialFolder` directory path on the
   * current host.
   *
   * Accepts canonical PascalCase names as well as case-insensitive, camelCase,
   * kebab-case, and snake_case equivalents of the 18 `SpecialFolder` variants.
   * Unknown folder names throw `TypeError`.
   *
   * @param folder `.NET SpecialFolder` name (such as `"ApplicationData"` or `"Temp"`).
   * @returns Resolved directory path, or `null` when that folder is not applicable on the host OS.
   * @throws {TypeError} when `folder` is not a string or not a recognized `SpecialFolder` name.
   * @example
   * ```ts
   * import { specialFolder } from "vael:os/dirs";
   *
   * const tmp = specialFolder("Temp");
   * console.log(tmp);
   * ```
   * @example
   * ```ts
   * import { specialFolder } from "vael:os/dirs";
   *
   * const appData = specialFolder("ApplicationData");
   * console.log(appData ?? "unavailable");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function specialFolder(folder: SpecialFolder): string | null;
}
