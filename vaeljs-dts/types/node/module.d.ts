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
     * const req = createRequire("npm://registry.npmjs.org/left-pad/1.3.0/0/index.js");
     * console.log(req.resolve("./index.js"));
     *
     * try {
     *   createRequire(import.meta.url);
     * } catch (err) {
     *   console.error((err as { code?: string }).code); // "ERR_UNSUPPORTED"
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
   * Confined CommonJS loader returned by `createRequire()`.
   *
   * On `vjs` and `vjs-lite` the function resolves only inside the `npm://`
   * package or opted-in `local_cjs_root` that `createRequire` was anchored to.
   * A user script never receives this object: `createRequire` throws first.
   * `wasm32` does not return it.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NodeRequire {
    /**
     * Load a confined CommonJS or JSON module.
     *
     * @param id Relative specifier, `node:` builtin, or path inside the anchor.
     * @throws {Error} `ERR_UNSUPPORTED` for host paths, undeclared packages, `.node` addons, and unshipped builtins.
     * @throws {Error} `ERR_REQUIRE_ESM` for ECMAScript targets.
     * @throws {Error} `ERR_INVALID_ARG_TYPE` when `id` is not a string.
     * @example
     * ```ts
     * import type { NodeRequire } from "node:module";
     *
     * function tryRequire(req: NodeRequire, id: string): unknown {
     *   return req(id);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    (id: string): any;
    /** Module path resolver. @since 0.0.0-alpha.2 */
    resolve: RequireResolve;
    /**
     * Confined module cache. Deleting a cache entry drops it so the next load
     * evaluates that module again. `cache` is writable.
     * @since 0.0.0-alpha.2
     */
    cache: Record<string, unknown>;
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
   * Confined CommonJS loader factory.
   *
   * User scripts stay strict ESM. `createRequire(filename)` returns a confined
   * loader only when `filename` is an `npm://` URL already in the resolved
   * npm graph (unless `--no-npm-cjs`) or a `file://` URL / path inside an
   * embedder's opted-in `local_cjs_root`. Every other filename throws.
   *
   * - `vjs` and `vjs-lite`: works for in-graph `npm://` URLs and opted-in local
   *   roots. A normal user `file:` script throws `ERR_UNSUPPORTED`.
   * - `wasm32`: throws `ERR_UNSUPPORTED`. Wasm does not enable `node-compat`
   *   or CommonJS.
   * - `--no-npm-cjs` with no `local_cjs_root`: throws `ERR_UNSUPPORTED`.
   *
   * The returned loader cannot read host files outside its package or root,
   * cannot load `.node` addons, and does not install `Buffer`, `process`, or
   * timers on `globalThis`.
   *
   * @param filename `npm://` URL, `file://` URL, or path used as the resolution anchor.
   * @returns A confined CommonJS loader.
   * @throws {Error} `ERR_UNSUPPORTED` when `filename` is a normal user script, a path outside `local_cjs_root`, an unshipped builtin, or CommonJS is unavailable (`wasm32`, `--no-npm-cjs`, or no `node-compat`).
   * @throws {Error} `ERR_REQUIRE_ESM` when the confined loader targets an ECMAScript module.
   * @throws {Error} `ERR_INVALID_ARG_TYPE` when `filename` is not a string or URL.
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
  export function createRequire(filename: string | import("node:url").URL): NodeRequire;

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
