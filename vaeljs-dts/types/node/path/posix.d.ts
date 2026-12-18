/**
 * Node-compatible POSIX path manipulation utilities (`node:path/posix`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed. Always uses POSIX `"/"` separators and `":"`
 * delimiters regardless of the host operating system.
 *
 * @example
 * ```ts
 * import posix from "node:path/posix";
 *
 * console.log(posix.join("/etc", "vael", "config.json"));
 * console.log(posix.dirname("/var/log/app.log"));
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:path/posix" {
  /**
   * Parsed components returned by `parse(path)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface ParsedPath {
    /**
     * Root of the POSIX path (`"/"` for absolute paths, `""` for relative).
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
     * Platform-specific path segment separator (`"/"` for POSIX).
     *
     * @since 0.0.0-alpha.0
     */
    readonly sep: string;
    /**
     * Platform-specific `PATH` environment variable delimiter (`":"` for POSIX).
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.join("/usr", "local", "bin")); // "/usr/local/bin"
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.resolve("/var", "log", "../tmp")); // "/var/tmp"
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.normalize("/foo//bar/../baz")); // "/foo/baz"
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.relative("/a/b", "/a/c/d")); // "../c/d"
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.dirname("/var/log/app.log")); // "/var/log"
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.basename("/tmp/report.json", ".json")); // "report"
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.extname("/etc/hosts.bak")); // ".bak"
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.parse("/home/dev/app.ts").base); // "app.ts"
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.format({ dir: "/opt/app", base: "server.ts" }));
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
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.isAbsolute("/usr/bin")); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    isAbsolute(path: string): boolean;
    /**
     * Return `true` if `path` matches the glob `pattern` using POSIX rules.
     *
     * @param path Path string to test.
     * @param pattern Glob pattern string.
     * @returns `true` if `path` matches `pattern`, otherwise `false`.
     * @throws {TypeError} when `path` or `pattern` is not a string.
     * @example
     * ```ts
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.matchesGlob("src/main.ts", "src/*.ts")); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    matchesGlob(path: string, pattern: string): boolean;
    /**
     * Return `path` unchanged on POSIX.
     *
     * @param path Path string to convert.
     * @returns `path` unchanged.
     * @throws {TypeError} when `path` is not a string.
     * @example
     * ```ts
     * import posix, { type PlatformPath } from "node:path/posix";
     *
     * const p: PlatformPath = posix;
     * console.log(p.toNamespacedPath("/var/log/app.log"));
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
     * import path from "node:path/posix";
     *
     * console.log(path._makeLong("/var/log/app.log"));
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
   * POSIX path segment separator (`"/"`).
   *
   * @since 0.0.0-alpha.0
   */
  export const sep: "/";
  /**
   * POSIX path list delimiter (`":"`).
   *
   * @since 0.0.0-alpha.0
   */
  export const delimiter: ":";
  /**
   * Join path segments and normalize the result using POSIX rules.
   *
   * @param paths Path segments to join.
   * @returns Normalized POSIX path string.
   * @throws {TypeError} when any segment is not a string.
   * @example
   * ```ts
   * import { join } from "node:path/posix";
   *
   * console.log(join("/usr", "local", "bin")); // "/usr/local/bin"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function join(...paths: string[]): string;
  /**
   * Resolve a sequence of paths into an absolute POSIX path.
   *
   * @param paths Sequence of path segments processed from right to left.
   * @returns Resolved absolute POSIX path string.
   * @throws {TypeError} when any segment is not a string.
   * @example
   * ```ts
   * import { resolve } from "node:path/posix";
   *
   * console.log(resolve("/etc", "vael", "../nginx")); // "/etc/nginx"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function resolve(...paths: string[]): string;
  /**
   * Normalize a POSIX path, resolving `.` and `..` segments.
   *
   * @param path POSIX path string to normalize.
   * @returns Normalized POSIX path string.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { normalize } from "node:path/posix";
   *
   * console.log(normalize("/a/b//c/../d")); // "/a/b/d"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function normalize(path: string): string;
  /**
   * Solve the relative POSIX path from `from` to `to`.
   *
   * @param from Origin POSIX path.
   * @param to Destination POSIX path.
   * @returns Relative POSIX path string from `from` to `to`.
   * @throws {TypeError} when `from` or `to` is not a string.
   * @example
   * ```ts
   * import { relative } from "node:path/posix";
   *
   * console.log(relative("/var/log", "/var/tmp/out.txt")); // "../tmp/out.txt"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function relative(from: string, to: string): string;
  /**
   * Return the directory name of `path` using POSIX rules.
   *
   * @param path POSIX path string to inspect.
   * @returns Parent directory portion of `path`.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { dirname } from "node:path/posix";
   *
   * console.log(dirname("/usr/local/bin/vjs")); // "/usr/local/bin"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function dirname(path: string): string;
  /**
   * Return the last portion of `path`, optionally stripping `suffix`.
   *
   * @param path POSIX path string to inspect.
   * @param suffix Optional trailing suffix to strip when matched.
   * @returns Final path component.
   * @throws {TypeError} when `path` or `suffix` (when provided) is not a string.
   * @example
   * ```ts
   * import { basename } from "node:path/posix";
   *
   * console.log(basename("/tmp/archive.tar.gz", ".gz")); // "archive.tar"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function basename(path: string, suffix?: string): string;
  /**
   * Return the extension of `path`.
   *
   * @param path POSIX path string to inspect.
   * @returns Extension including leading dot, or `""` if none.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { extname } from "node:path/posix";
   *
   * console.log(extname("/home/dev/config.yaml")); // ".yaml"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function extname(path: string): string;
  /**
   * Parse `path` into `{ root, dir, base, ext, name }` using POSIX rules.
   *
   * @param path POSIX path string to parse.
   * @returns Parsed path components.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { parse } from "node:path/posix";
   *
   * console.log(parse("/etc/ssl/cert.pem"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function parse(path: string): ParsedPath;
  /**
   * Format a `FormatInputPathObject` into a POSIX path string.
   *
   * @param pathObject Object specifying path components.
   * @returns Formatted POSIX path string.
   * @throws {TypeError} when `pathObject` is not an object or any component is not a string.
   * @example
   * ```ts
   * import { format } from "node:path/posix";
   *
   * console.log(format({ dir: "/var/tmp", name: "pid", ext: ".lock" }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function format(pathObject: FormatInputPathObject): string;
  /**
   * Return `true` if `path` is an absolute POSIX path.
   *
   * @param path POSIX path string to test.
   * @returns `true` if `path` begins with `"/"`, otherwise `false`.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { isAbsolute } from "node:path/posix";
   *
   * console.log(isAbsolute("/etc/passwd")); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isAbsolute(path: string): boolean;
  /**
   * Return `true` if `path` matches the glob `pattern` using POSIX rules.
   *
   * @param path POSIX path string to test.
   * @param pattern Glob pattern string.
   * @returns `true` if `path` matches `pattern`, otherwise `false`.
   * @throws {TypeError} when `path` or `pattern` is not a string.
   * @example
   * ```ts
   * import { matchesGlob } from "node:path/posix";
   *
   * console.log(matchesGlob("lib/index.ts", "lib/*.ts")); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function matchesGlob(path: string, pattern: string): boolean;
  /**
   * Return `path` unchanged using POSIX rules.
   *
   * @param path POSIX path string.
   * @returns `path` unchanged.
   * @throws {TypeError} when `path` is not a string.
   * @example
   * ```ts
   * import { toNamespacedPath } from "node:path/posix";
   *
   * console.log(toNamespacedPath("/tmp/socket")); // "/tmp/socket"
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
   * import { _makeLong } from "node:path/posix";
   *
   * console.log(_makeLong("/tmp/socket"));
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
   * Default export mirroring `node:path/posix` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: PlatformPath;
  /**
   * Default export object providing the POSIX `PlatformPath` API.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
