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
     * @param options Omit `paths` or pass an empty array. Nonempty `paths` overrides throw `ERR_UNSUPPORTED`.
     * @returns Resolved filesystem path or built-in specifier.
     * @example
     * ```ts
     * import { createRequire } from "node:module";
     *
     * // Run with: vjs --local-cjs-root . main.mjs
     * const req = createRequire(import.meta.url);
     * console.log(req.resolve("node:path", { paths: [] }));
     * ```
     * @since 0.0.0-alpha.2
     */
    (request: string, options?: { paths?: string[] }): string;

    /**
     * Confined loaders do not expose search directories.
     *
     * @param request Module specifier.
     * @returns Always `[]` on VaelJS, including for built-ins.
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
   * On `vjs` and `vjs-lite`, the loader uses the resolved `npm://` graph or
   * the local directory granted by `--local-cjs-root <dir>` (or the embedder's
   * `local_cjs_root`). Local scripts without that opt-in and `wasm32` do not
   * receive this loader.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NodeRequire {
    /**
     * Load a confined CommonJS or JSON module.
     *
     * @param id Relative specifier, `node:` builtin, or path inside the anchor.
     * @throws {Error} `ERR_UNSUPPORTED` for host paths, undeclared packages, and unshipped builtins.
     * @throws {Error} `ERR_NATIVE_NOT_BUILT`, `ERR_NATIVE_DENIED`, or `ERR_NATIVE_UNSUPPORTED_ENGINE` for a `.node` addon.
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
    /**
     * Inert compatibility extension table shared with `Module._extensions`.
     *
     * Contains built-in `.js` and `.json` stubs that throw `ERR_UNSUPPORTED`;
     * the `.node` handler delegates to `process.dlopen` and throws the engine's
     * native error (`ERR_NATIVE_NOT_BUILT`, `ERR_NATIVE_DENIED`, or
     * `ERR_NATIVE_UNSUPPORTED_ENGINE`). Writes to this table do not affect
     * confined CommonJS loading.
     *
     * @since 0.0.0-alpha.2
     */
    extensions: ModuleExtensions;
    /** Always `undefined` (ESM runtime). @since 0.0.0-alpha.2 */
    readonly main: unknown;
  }

  /**
   * Stub extension handler signature in `Module._extensions` and `NodeRequire.extensions`.
   *
   * Confined CommonJS loading never consults `Module._extensions`. The built-in
   * `.js` and `.json` handlers throw `ERR_UNSUPPORTED`; the `.node` handler
   * delegates to `process.dlopen` and throws the engine's native error.
   *
   * @since 0.0.0-alpha.14
   */
  export type ModuleExtensionHandler = (module: Module, filename: string) => unknown;

  /**
   * Inert compatibility extension table (`Module._extensions` and CommonJS `.extensions`).
   *
   * Mutations to this object are retained as plain properties but do not affect
   * CommonJS module loading; built-in `.js` and `.json` handlers throw
   * `ERR_UNSUPPORTED`, and the `.node` handler delegates to `process.dlopen`.
   *
   * @since 0.0.0-alpha.14
   */
  export interface ModuleExtensions {
    ".js": ModuleExtensionHandler;
    ".json": ModuleExtensionHandler;
    ".node": ModuleExtensionHandler;
    [ext: string]: ModuleExtensionHandler | undefined;
  }

  /**
   * Node-compatible `Module` constructor and metadata class.
   *
   * @since 0.0.0-alpha.14
   */
  export class Module {
    /**
     * Construct a confined `Module` metadata record.
     *
     * @example
     * ```ts
     * import { Module } from "node:module";
     *
     * const record = new Module("./entry.js");
     * console.log(record.id, record.loaded);
     * ```
     * @since 0.0.0-alpha.14
     */
    constructor(id?: string, parent?: Module | null);
    id: string;
    path: string;
    exports: unknown;
    parent: Module | null;
    filename: string | null;
    loaded: boolean;
    children: Module[];
    paths: string[];
    /**
     * Confined placeholder for `Module.prototype.load`.
     *
     * @example
     * ```ts
     * import { Module } from "node:module";
     *
     * console.log(typeof Module.prototype.load);
     * ```
     * @since 0.0.0-alpha.14
     */
    load(filename: string): void;
    /**
     * Confined placeholder for the CommonJS module loader method on `Module.prototype`.
     *
     * @example
     * ```ts
     * import { Module } from "node:module";
     *
     * const mod = new Module("./entry.js");
     * console.log(mod.id);
     * ```
     * @since 0.0.0-alpha.14
     */
    require(id: string): unknown;
    /**
     * Confined placeholder for `Module.prototype._compile` (arity 3).
     *
     * @example
     * ```ts
     * import { Module } from "node:module";
     *
     * console.log(Module.prototype._compile.length);
     * ```
     * @since 0.0.0-alpha.14
     */
    _compile(content: string, filename: string, format?: string): unknown;

    static Module: typeof Module;
    static _cache: Record<string, Module>;
    /**
     * Inert compatibility extension table (`NodeRequire.extensions`); writes do
     * not affect loading and built-in handlers throw `ERR_UNSUPPORTED`.
     * @since 0.0.0-alpha.14
     */
    static _extensions: ModuleExtensions;
    /**
     * Confined `_findPath` compatibility stub.
     *
     * Never scans host or confined directories and always returns `false` for
     * valid string `request` values.
     *
     * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `request` is not a string.
     * @example
     * ```ts
     * import { Module } from "node:module";
     *
     * console.log(Module._findPath("./missing.js", [])); // false
     * ```
     * @since 0.0.0-alpha.14
     */
    static _findPath(request: string, paths: readonly string[], isMain?: boolean): string | false;
    /**
     * Compute candidate `node_modules` directory paths above `from`.
     *
     * @example
     * ```ts
     * import { Module } from "node:module";
     *
     * console.log(Module._nodeModulePaths("/app/src"));
     * ```
     * @since 0.0.0-alpha.14
     */
    static _nodeModulePaths(from: string): string[];
    /**
     * Confined static alias of `_resolveFilename`.
     *
     * @example
     * ```ts
     * import { Module } from "node:module";
     *
     * console.log(Module._resolveFilename("node:path"));
     * ```
     * @since 0.0.0-alpha.14
     */
    static _resolveFilename(request: string, parent?: Module | null, isMain?: boolean, options?: { paths?: string[] }): string;
    static readonly builtinModules: readonly string[];
    static createRequire: typeof createRequire;
    static findPackageJSON: typeof findPackageJSON;
    static readonly globalPaths: readonly string[];
    static isBuiltin: typeof isBuiltin;
    static syncBuiltinESMExports: typeof syncBuiltinESMExports;
    /**
     * Wrap CommonJS module body source with `Module.wrapper`.
     *
     * @example
     * ```ts
     * import { Module } from "node:module";
     *
     * console.log(Module.wrap("module.exports = 1;"));
     * ```
     * @since 0.0.0-alpha.14
     */
    static wrap(script: string): string;
    static readonly wrapper: readonly [string, string];
  }

  /** Confined legacy cache object on `Module._cache`. @since 0.0.0-alpha.14 */
  export const _cache: Record<string, Module>;
  /**
   * Inert compatibility extension handler map (`Module._extensions`); writes do
   * not affect loading and built-in handlers throw `ERR_UNSUPPORTED`.
   * @since 0.0.0-alpha.14
   */
  export const _extensions: ModuleExtensions;
  /**
   * Confined legacy module path finder (`Module._findPath`).
   *
   * Never scans host or confined directories and always returns `false` for
   * valid string `request` values.
   *
   * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `request` is not a string.
   * @example
   * ```ts
   * import { _findPath } from "node:module";
   *
   * console.log(_findPath("./missing.js", [])); // false
   * ```
   * @since 0.0.0-alpha.14
   */
  export function _findPath(request: string, paths: readonly string[], isMain?: boolean): string | false;
  /**
   * Compute `node_modules` lookup paths from a directory (`Module._nodeModulePaths`).
   *
   * @example
   * ```ts
   * import { _nodeModulePaths } from "node:module";
   *
   * console.log(_nodeModulePaths("/app/src"));
   * ```
   * @since 0.0.0-alpha.14
   */
  export function _nodeModulePaths(from: string): string[];
  /**
   * Confined legacy filename resolver (`Module._resolveFilename`).
   *
   * @example
   * ```ts
   * import { _resolveFilename } from "node:module";
   *
   * console.log(_resolveFilename("node:path"));
   * ```
   * @since 0.0.0-alpha.14
   */
  export function _resolveFilename(request: string, parent?: Module | null, isMain?: boolean, options?: { paths?: string[] }): string;
  /** Read-only global module lookup paths. @since 0.0.0-alpha.14 */
  export const globalPaths: readonly string[];
  /**
   * Wrap CommonJS body text with `Module.wrapper`.
   *
   * @example
   * ```ts
   * import { wrap } from "node:module";
   *
   * console.log(wrap("exports.ok = true;"));
   * ```
   * @since 0.0.0-alpha.14
   */
  export function wrap(script: string): string;
  /** Two-element `[prefix, suffix]` wrapper array (`Module.wrapper`). @since 0.0.0-alpha.14 */
  export const wrapper: readonly [string, string];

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
   * npm graph (unless `--no-npm-cjs`) or when both the local caller and the
   * `file://` URL or path are inside the opted-in root. Every other filename
   * throws.
   *
   * - `vjs` and `vjs-lite`: pass `--local-cjs-root <dir>` before the entry
   *   script to opt in, or set `local_cjs_root` when embedding. Local files
   *   are denied by default.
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
   * @throws {Error} `ERR_UNSUPPORTED` for ungranted local files, paths outside the grant, or unavailable CommonJS support.
   * @throws {Error} `ERR_REQUIRE_ESM` when the confined loader targets an ECMAScript module.
   * @throws {Error} `ERR_INVALID_ARG_TYPE` when `filename` is not a string or URL.
   * @example
   * ```ts
   * // main.mjs: run with `vjs --local-cjs-root . main.mjs` (also works with vjs-lite).
   * import { createRequire } from "node:module";
   *
   * const load = createRequire(import.meta.url);
   * console.log(load("node:path").join("dir", "file"));
   * ```
   * @example
   * ```ts
   * // The same local entry without --local-cjs-root is denied.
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
   * Default export: the `Module` constructor with all `node:module` helpers attached.
   *
   * @since 0.0.0-alpha.2
   */
  export default Module;
}
