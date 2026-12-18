/**
 * Node-compatible Windows path manipulation utilities (`node:path/win32`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed. Always uses Windows `"\\"` separators and
 * `";"` delimiters regardless of the host operating system.
 *
 * @example
 * ```ts
 * import win32 from "node:path/win32";
 *
 * console.log(win32.join("C:\\Users", "dev", "app.ts"));
 * console.log(win32.basename("C:\\temp\\report.txt", ".txt"));
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:path/win32" {
  /**
   * Parsed components returned by `parse(path)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface ParsedPath {
    /**
     * Root of the Windows path (such as `"C:\\"`, `"\\\\server\\share\\"`, or `""`).
     *
     * @since 0.0.0-alpha.0
     */
    root: string;
    /**
     * Directory portion of the path (a separator run immediately before the final component is preserved).
     *
     * @since 0.0.0-alpha.0
     */
    dir: string;
    /**
     * Final path component including file extension (for example `"file.txt"`).
     *
     * @since 0.0.0-alpha.0
     */
    base: string;
    /**
     * File extension including leading dot (for example `".txt"`), or `""`.
     *
     * @since 0.0.0-alpha.0
     */
    ext: string;
    /**
     * Final path component without its extension (for example `"file"`).
     *
     * @since 0.0.0-alpha.0
     */
    name: string;
  }

  /**
   * Input object accepted by `format(pathObject)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface FormatInputPathObject {
    /**
     * Root prefix used when `dir` is omitted.
     *
     * @since 0.0.0-alpha.0
     */
    root?: string;
    /**
     * Directory portion (takes precedence over `root` when provided).
     *
     * @since 0.0.0-alpha.0
     */
    dir?: string;
    /**
     * Complete filename (takes precedence over `name` and `ext` when provided).
     *
     * @since 0.0.0-alpha.0
     */
    base?: string;
    /**
     * File extension used when `base` is omitted.
     *
     * @since 0.0.0-alpha.0
     */
    ext?: string;
    /**
     * Base filename without extension used when `base` is omitted.
     *
     * @since 0.0.0-alpha.0
     */
    name?: string;
  }

  /**
   * Platform-specific path manipulation interface (`node:path`, `posix`, `win32`).
   *
   * @since 0.0.0-alpha.0
   */
  export interface PlatformPath {
    /**
     * Platform-specific path segment separator (`"\\"` for Windows).
     *
     * @since 0.0.0-alpha.0
     */
    readonly sep: string;
    /**
     * Platform-specific `PATH` environment variable delimiter (`";"` for Windows).
     *
     * @since 0.0.0-alpha.0
     */
    readonly delimiter: string;
    /**
     * Join all given path segments together and normalize the resulting path.
     *
     * @param paths Path segments to join.
     * @returns Normalized joined path string.
     * @throws {TypeError} when any segment is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.join("C:\\Users", "dev", "app.ts"));
     * ```
     * @since 0.0.0-alpha.0
     */
    join(...paths: string[]): string;
    /**
     * Resolve a sequence of paths or path segments into an absolute path.
     *
     * @param paths Sequence of path segments processed from right to left.
     * @returns Resolved absolute path string.
     * @throws {TypeError} when any segment is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.resolve("C:\\work", "..\\build\\out.exe"));
     * ```
     * @since 0.0.0-alpha.0
     */
    resolve(...paths: string[]): string;
    /**
     * Normalize `path`, resolving `"."` and `".."` segments.
     *
     * @param path Path string to normalize.
     * @returns Normalized path string.
     * @throws {TypeError} when `path` is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.normalize("C:\\foo\\\\bar\\..\\baz"));
     * ```
     * @since 0.0.0-alpha.0
     */
    normalize(path: string): string;
    /**
     * Return the relative path from `from` to `to`.
     *
     * @param from Origin path.
     * @param to Destination path.
     * @returns Relative path string from `from` to `to`.
     * @throws {TypeError} when `from` or `to` is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.relative("C:\\proj\\src", "C:\\proj\\dist\\app.js"));
     * ```
     * @since 0.0.0-alpha.0
     */
    relative(from: string, to: string): string;
    /**
     * Return the directory name of `path`.
     *
     * @param path Path string to inspect.
     * @returns Parent directory portion of `path`.
     * @throws {TypeError} when `path` is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.dirname("C:\\Users\\dev\\notes.txt"));
     * ```
     * @since 0.0.0-alpha.0
     */
    dirname(path: string): string;
    /**
     * Return the last portion of `path`, optionally stripping a trailing `suffix`.
     *
     * @param path Path string to inspect.
     * @param suffix Optional trailing extension or suffix to remove.
     * @returns Final path component.
     * @throws {TypeError} when `path` or `suffix` (when provided) is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.basename("C:\\temp\\report.txt", ".txt"));
     * ```
     * @since 0.0.0-alpha.0
     */
    basename(path: string, suffix?: string): string;
    /**
     * Return the extension of `path`, from the last `"."` in the basename to end of string.
     *
     * @param path Path string to inspect.
     * @returns Extension string including leading dot, or `""` if none.
     * @throws {TypeError} when `path` is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.extname("C:\\app\\config.json")); // ".json"
     * ```
     * @since 0.0.0-alpha.0
     */
    extname(path: string): string;
    /**
     * Parse `path` into `{ root, dir, base, ext, name }`.
     *
     * @param path Path string to parse.
     * @returns Object describing the constituent components of `path`.
     * @throws {TypeError} when `path` is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.parse("C:\\Users\\dev\\main.ts").root); // "C:\\"
     * ```
     * @since 0.0.0-alpha.0
     */
    parse(path: string): ParsedPath;
    /**
     * Format a `FormatInputPathObject` into a path string.
     *
     * @param pathObject Object specifying path components.
     * @returns Formatted path string.
     * @throws {TypeError} when `pathObject` is not an object or any present component is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.format({ dir: "C:\\app", base: "index.ts" }));
     * ```
     * @since 0.0.0-alpha.0
     */
    format(pathObject: FormatInputPathObject): string;
    /**
     * Return `true` if `path` is an absolute path.
     *
     * @param path Path string to test.
     * @returns `true` if `path` is absolute, otherwise `false`.
     * @throws {TypeError} when `path` is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.isAbsolute("C:\\Windows")); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    isAbsolute(path: string): boolean;
    /**
     * Return `true` if `path` matches the glob `pattern` using Windows rules.
     *
     * @param path Windows path string to test.
     * @param pattern Glob pattern string.
     * @returns `true` if `path` matches `pattern`, otherwise `false`.
     * @throws {TypeError} when `path` or `pattern` is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.matchesGlob("src\\app.ts", "src\\*.ts"));
     * ```
     * @since 0.0.0-alpha.2
     */
    matchesGlob(path: string, pattern: string): boolean;
    /**
     * Return an equivalent Windows namespace-prefixed path (`\\?\...` or `\\?\UNC\...`).
     *
     * @param path Windows path string to convert.
     * @returns Namespace-prefixed path string.
     * @throws {TypeError} when `path` is not a string.
     * @example
     * ```ts
     * import win32, { type PlatformPath } from "node:path/win32";
     *
     * const p: PlatformPath = win32;
     * console.log(p.toNamespacedPath("C:\\Users\\dev\\file.txt"));
     * ```
     * @since 0.0.0-alpha.2
     */
    toNamespacedPath(path: string): string;
    /**
     * Deprecated alias of `toNamespacedPath` retained for Node compatibility.
     *
     * @param path Path string to convert.
     * @returns Namespace-prefixed path on Windows, or `path` on POSIX.
     * @example
     * ```ts
     * import path from "node:path/win32";
     *
     * console.log(path._makeLong("C:\\Users\\dev\\file.txt"));
     * ```
     * @since 0.0.0-alpha.19
     */
    _makeLong(path: string): string;
    /**
     * POSIX-specific implementation of `PlatformPath`.
     *
     * @since 0.0.0-alpha.0
     */
    readonly posix: PlatformPath;
    /**
     * Windows-specific implementation of `PlatformPath`.
     *
     * @since 0.0.0-alpha.0
     */
    readonly win32: PlatformPath;
  }

  /**
   * Windows path segment separator (`"\\"`).
   *
   * @since 0.0.0-alpha.0
   */
  export const sep: "\\";
  /**
   * Windows path list delimiter (`";"`).
   *
   * @since 0.0.0-alpha.0
   */
  export const delimiter: ";";
  /**
   * Join path segments and normalize the result using Windows rules.
   *
   * @param paths Path segments to join.
   * @returns Normalized Windows path string.
   * @throws {TypeError} when any segment is not a string.
   * @example
   * ```ts
   * import { join } from "node:path/win32";
   *
   * console.log(join("C:\\Users", "dev", "project")); // "C:\\Users\\dev\\project"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function join(...paths: string[]): string;
  /**
   * Resolve a sequence of paths into an absolute Windows path.
   *
   * @param paths Sequence of path segments processed from right to left.
   * @returns Resolved absolute Windows path string.
   * @throws {TypeError} when any segment is not a string.
   * @example
   * ```ts
   * import { resolve } from "node:path/win32";
   *
   * console.log(resolve("C:\\Users\\dev", "..\\public")); // "C:\\Users\\public"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function resolve(...paths: string[]): string;
  /**
   * Normalize a Windows path, resolving `.` and `..` segments.
   *
   * @param path Windows path string to normalize.
   * @returns Normalized Windows path string.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { normalize } from "node:path/win32";
   *
   * console.log(normalize("C:\\temp\\\\logs\\..\\app.log"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function normalize(path: string): string;
  /**
   * Solve the relative Windows path from `from` to `to`.
   *
   * @param from Origin Windows path.
   * @param to Destination Windows path.
   * @returns Relative Windows path string from `from` to `to`.
   * @throws {TypeError} when `from` or `to` is not a string.
   * @example
   * ```ts
   * import { relative } from "node:path/win32";
   *
   * console.log(relative("C:\\data\\test", "C:\\data\\impl\\run.ts"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function relative(from: string, to: string): string;
  /**
   * Return the directory name of `path` using Windows rules.
   *
   * @param path Windows path string to inspect.
   * @returns Parent directory portion of `path`.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { dirname } from "node:path/win32";
   *
   * console.log(dirname("C:\\Users\\dev\\config.json")); // "C:\\Users\\dev"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function dirname(path: string): string;
  /**
   * Return the last portion of `path`, optionally stripping `suffix`.
   *
   * @param path Windows path string to inspect.
   * @param suffix Optional trailing suffix to strip when matched.
   * @returns Final path component.
   * @throws {TypeError} when `path` or `suffix` (when provided) is not a string.
   * @example
   * ```ts
   * import { basename } from "node:path/win32";
   *
   * console.log(basename("C:\\app\\server.exe", ".exe")); // "server"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function basename(path: string, suffix?: string): string;
  /**
   * Return the extension of `path`.
   *
   * @param path Windows path string to inspect.
   * @returns Extension including leading dot, or `""` if none.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { extname } from "node:path/win32";
   *
   * console.log(extname("C:\\docs\\readme.md")); // ".md"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function extname(path: string): string;
  /**
   * Parse `path` into `{ root, dir, base, ext, name }` using Windows rules.
   *
   * @param path Windows path string to parse.
   * @returns Parsed path components.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { parse } from "node:path/win32";
   *
   * console.log(parse("C:\\Users\\dev\\notes.txt"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function parse(path: string): ParsedPath;
  /**
   * Format a `FormatInputPathObject` into a Windows path string.
   *
   * @param pathObject Object specifying path components.
   * @returns Formatted Windows path string.
   * @throws {TypeError} when `pathObject` is not an object or any component is not a string.
   * @example
   * ```ts
   * import { format } from "node:path/win32";
   *
   * console.log(format({ root: "C:\\", dir: "C:\\temp", base: "out.log" }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function format(pathObject: FormatInputPathObject): string;
  /**
   * Return `true` if `path` is an absolute Windows path.
   *
   * @param path Windows path string to test.
   * @returns `true` if `path` is an absolute Windows path (drive root or UNC path), otherwise `false`.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { isAbsolute } from "node:path/win32";
   *
   * console.log(isAbsolute("D:\\Projects")); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isAbsolute(path: string): boolean;
  /**
   * Return `true` if `path` matches the glob `pattern` using Windows rules.
   *
   * @param path Windows path string to test.
   * @param pattern Glob pattern string.
   * @returns `true` if `path` matches `pattern`, otherwise `false`.
   * @throws {TypeError} when `path` or `pattern` is not a string.
   * @example
   * ```ts
   * import { matchesGlob } from "node:path/win32";
   *
   * console.log(matchesGlob("C:\\src\\main.ts", "C:\\src\\*.ts"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function matchesGlob(path: string, pattern: string): boolean;
  /**
   * Return an equivalent Windows namespace-prefixed path (`\\?\...` or `\\?\UNC\...`).
   *
   * @param path Windows path string to convert.
   * @returns Namespace-prefixed path string.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { toNamespacedPath } from "node:path/win32";
   *
   * console.log(toNamespacedPath("C:\\very\\long\\path"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function toNamespacedPath(path: string): string;
  /**
   * Deprecated alias of `toNamespacedPath` retained for Node compatibility.
   *
   * @param path Path string to convert.
   * @returns Namespace-prefixed path on Windows, or `path` on POSIX.
   * @example
   * ```ts
   * import { _makeLong } from "node:path/win32";
   *
   * console.log(_makeLong("C:\\very\\long\\path"));
   * ```
   * @since 0.0.0-alpha.19
   */
  export function _makeLong(path: string): string;
  /**
   * POSIX path utilities.
   *
   * @since 0.0.0-alpha.0
   */
  export const posix: PlatformPath;
  /**
   * Windows path utilities.
   *
   * @since 0.0.0-alpha.0
   */
  export const win32: PlatformPath;

  /**
   * Default export mirroring `node:path/win32` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: PlatformPath;
  /**
   * Default export object providing the Windows `PlatformPath` API.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
