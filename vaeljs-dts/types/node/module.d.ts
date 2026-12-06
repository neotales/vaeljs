/**
 * Node-compatible module metadata and CommonJS loader helpers (`node:module`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { builtinModules, isBuiltin } from "node:module";
 *
 * console.log(isBuiltin("node:fs"));
 * console.log(builtinModules.includes("fs"));
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:module" {
  /**
   * Resolution function attached as `.resolve` on the loader returned by `createRequire()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RequireResolve {
    /**
     * Resolve a module specifier relative to the base path of `createRequire()`.
     *
     * @param request Module specifier or relative path.
     * @param options Optional search path overrides.
     * @returns Resolved filesystem path or built-in specifier.
     * @example
     * ```ts
     * import { createRequire } from "node:module";
     *
     * try {
     *   const req = createRequire(import.meta.url);
     *   console.log(req.resolve("./config.json"));
     * } catch (err) {
     *   console.error((err as NodeJS.ErrnoException).code); // "ERR_UNSUPPORTED" in VaelJS
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    (request: string, options?: { paths?: string[] }): string;

    /**
     * Return candidate search directories for resolving `request`, or `null`
     * when `request` is a core module.
     *
     * @param request Module specifier.
     * @returns Array of lookup paths, or `null`.
     * @example
     * ```ts
     * import type { RequireResolve } from "node:module";
     *
     * function inspectPaths(resolve: RequireResolve, id: string): string[] | null {
     *   return resolve.paths(id);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    paths(request: string): string[] | null;
  }

  /**
   * CommonJS stub loader returned by `createRequire()`.
   *
   * VaelJS is ESM-only (Zero-CJS): invoking the returned function or `.resolve()`
   * throws `TypeError` with `code = "ERR_UNSUPPORTED"`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NodeRequire {
    /**
     * Always throws `ERR_UNSUPPORTED` because CommonJS loading is not supported in VaelJS.
     *
     * @param id Module specifier or path.
     * @throws {TypeError} with `code = "ERR_UNSUPPORTED"`.
     * @example
     * ```ts
     * import type { NodeRequire } from "node:module";
     *
     * function tryRequire(req: NodeRequire, id: string): void {
     *   req(id); // Always throws ERR_UNSUPPORTED in VaelJS
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    (id: string): never;
    /** Module path resolver (throws `ERR_UNSUPPORTED` when invoked). @since 0.0.0-alpha.2 */
    resolve: RequireResolve;
    /** Empty read-only placeholder cache map. @since 0.0.0-alpha.2 */
    readonly cache: Record<string, unknown>;
    /** Empty read-only extension handler map. @since 0.0.0-alpha.2 */
    readonly extensions: Record<string, unknown>;
    /** Always `undefined` (ESM runtime). @since 0.0.0-alpha.2 */
    readonly main: unknown;
  }

  /**
   * List of bare Node built-in module names supported by this runtime.
   *
   * @since 0.0.0-alpha.2
   */
  export const builtinModules: readonly string[];

  /**
   * Unsupported CommonJS loader stub (Zero-CJS).
   *
   * VaelJS is strictly ESM-only without CommonJS loading: calling `createRequire()`
   * always throws an `Error` with `code = "ERR_UNSUPPORTED"`.
   *
   * @param filename File path or `file://` URL used as the resolution anchor.
   * @returns Never returns.
   * @throws {Error} Always throws with `code = "ERR_UNSUPPORTED"`.
   * @example
   * ```ts
   * import { createRequire } from "node:module";
   *
   * try {
   *   createRequire(import.meta.url);
   * } catch (err) {
   *   console.error((err as { code?: string }).code); // "ERR_UNSUPPORTED"
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createRequire(filename: string | import("node:url").URL): never;

  /**
   * Locate the nearest `package.json` file starting from `specifier`.
   *
   * @param specifier Starting file path, directory path, or `file://` URL.
   * @param base Optional base path or URL when `specifier` is a package name.
   * @returns Path to the nearest `package.json`, or `undefined` if none is found.
   * @example
   * ```ts
   * import { findPackageJSON } from "node:module";
   *
   * const pkgPath = findPackageJSON(import.meta.url);
   * console.log(pkgPath);
   * ```
   * @example
   * ```ts
   * import { findPackageJSON } from "node:module";
   *
   * const depPkg = findPackageJSON("some-package", import.meta.url);
   * console.log(depPkg);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function findPackageJSON(
    specifier: string | import("node:url").URL,
    base?: string | import("node:url").URL,
  ): string | undefined;

  /**
   * Return `true` if `moduleName` names a built-in module (with or without `"node:"`).
   *
   * @param moduleName Module specifier to test.
   * @returns `true` if built-in, otherwise `false`.
   * @example
   * ```ts
   * import { isBuiltin } from "node:module";
   *
   * console.log(isBuiltin("node:fs")); // true
   * console.log(isBuiltin("lodash")); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isBuiltin(moduleName: string): boolean;

  /**
   * Synchronize live bindings between ESM and CommonJS views of built-in modules.
   *
   * @example
   * ```ts
   * import { syncBuiltinESMExports } from "node:module";
   *
   * syncBuiltinESMExports();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function syncBuiltinESMExports(): void;

  /**
   * Default export mirroring `node:module` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Built-in module name list. @since 0.0.0-alpha.2 */
    readonly builtinModules: readonly string[];
    /** Create a CommonJS loader anchored at `filename`. @since 0.0.0-alpha.2 */
    createRequire: typeof createRequire;
    /** Locate the nearest `package.json`. @since 0.0.0-alpha.2 */
    findPackageJSON: typeof findPackageJSON;
    /** Test whether a specifier refers to a built-in module. @since 0.0.0-alpha.2 */
    isBuiltin: typeof isBuiltin;
    /** Sync ESM/CJS built-in exports. @since 0.0.0-alpha.2 */
    syncBuiltinESMExports: typeof syncBuiltinESMExports;
  };
  /**
   * Default export object providing the `node:module` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
