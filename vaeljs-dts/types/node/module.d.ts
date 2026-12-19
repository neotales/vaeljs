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
     * Search paths for a request, mirroring Node: `null` for built-ins, the
     * parent directory for relative requests, and the `node_modules`
     * lookup chain (no global roots) for bare or absolute requests.
     *
     * @param request Module specifier.
     * @returns `null` for built-ins; otherwise the confined lookup chain.
     * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `request` is not a string.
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
    /**
     * Trusted-local-caller-gated view of the local confined CommonJS cache
     * (matching `NodeRequire.cache` for local modules, where deleting a key
     * evicts the cached entry so the next load re-evaluates it). Untrusted/
     * confined callers (`npm://`, `node:vm`, eval, remote) receive an inert
     * empty null-prototype object instead. npm package instances keep
     * isolated caches that are not exposed here. This is distinct from the
     * named ESM export `_cache`, which is always inert (see below).
     *
     * @since 0.0.0-alpha.14
     */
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
    static SourceMap: typeof SourceMap;
    static readonly constants: typeof constants;
    static enableCompileCache: typeof enableCompileCache;
    static findSourceMap: typeof findSourceMap;
    static flushCompileCache: typeof flushCompileCache;
    static getCompileCacheDir: typeof getCompileCacheDir;
    static getSourceMapsSupport: typeof getSourceMapsSupport;
    static register: typeof register;
    static registerHooks: typeof registerHooks;
    static runMain: typeof runMain;
    static setSourceMapsSupport: typeof setSourceMapsSupport;
    static stripTypeScriptTypes: typeof stripTypeScriptTypes;
    static _initPaths: typeof _initPaths;
    static _load: typeof _load;
    static readonly _pathCache: Record<string, string>;
    static _preloadModules: typeof _preloadModules;
    static _resolveLookupPaths: typeof _resolveLookupPaths;
  }

  /**
   * Intentionally inert empty null-prototype object. Unlike
   * `Module._cache` on the default/constructor export (a
   * trusted-local-caller-gated view of the local confined CommonJS cache,
   * matching `NodeRequire.cache` for local modules, where deleting a key
   * evicts the cached entry), this named ESM export is not synced by
   * `syncBuiltinESMExports()`, so ESM importers cannot reach local CJS
   * module records or bound `NodeRequire` functions. Untrusted/confined
   * callers (`npm://`, `node:vm`, eval, remote) likewise receive an inert
   * empty null-prototype object via `Module._cache`.
   *
   * @since 0.0.0-alpha.14
   */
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
   * The returned loader cannot read host files outside its package or root
   * and does not install `Buffer`, `process`, or timers on `globalThis`.
   * Loading `.node` addons through it is governed by `--allow-native` on
   * `vjs` (available to ESM callers and to confined local CommonJS
   * modules, never to npm packages); `vjs-lite` throws
   * `ERR_NATIVE_UNSUPPORTED_ENGINE`.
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
   * Locate the nearest `package.json` file for `specifier`, mirroring Node
   * v26 resolution: relative/absolute specifiers resolve against `base`
   * and must exist, bare specifiers resolve through `node_modules`, and
   * the upward walk starts at the resolved target's directory.
   *
   * @param specifier Module specifier, file path, or `file://` URL.
   * @param base Base URL (required unless `specifier` is an absolute file URL).
   * @returns Path to the nearest `package.json`, or `undefined` if none is found.
   * @throws {Error} `ERR_MODULE_NOT_FOUND` when the target does not exist.
   * @throws {TypeError} `ERR_INVALID_URL` for a non-URL relative base.
   * @throws {Error} `ERR_UNSUPPORTED_RESOLVE_REQUEST` without a base for a
   * relative or absolute-path specifier.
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
   * Minimal source-map payload reader mirroring Node's internal
   * `SourceMap`: `findEntry` maps a generated position (0-based) to its
   * original position, and `findOrigin(lineNumber, columnNumber)` maps a
   * generated (1-based) position to its original source location.
   *
   * @example
   * ```ts
   * import { SourceMap } from "node:module";
   *
   * const map = new SourceMap({ version: 3, file: "x.js", sources: ["x.ts"], names: [], mappings: "AAAA" });
   * console.log(map.findEntry(0, 0));
   * ```
   * @since 0.0.0-alpha.24
   */
  export class SourceMap {
    /**
     * @example
     * ```ts
     * import { SourceMap } from "node:module";
     *
     * const map = new SourceMap({ version: 3, sources: ["x.ts"], names: [], mappings: "AAAA" });
     * ```
     * @since 0.0.0-alpha.24
     */
    constructor(payload: {
      version: number;
      file?: string;
      sources: string[];
      sourcesContent?: (string | null)[];
      names: string[];
      mappings: string;
      sourceRoot?: string;
    });
    readonly payload: {
      version: number;
      file?: string;
      sources: string[];
      sourcesContent?: (string | null)[];
      names: string[];
      mappings: string;
      sourceRoot?: string;
    };
    readonly lineLengths: unknown;
    /**
     * @example
     * ```ts
     * import { SourceMap } from "node:module";
     *
     * const map = new SourceMap({ version: 3, sources: ["x.ts"], names: [], mappings: "AAAA" });
     * console.log(map.findEntry(0, 0));
     * ```
     * @since 0.0.0-alpha.24
     */
    findEntry(line: number, column: number): {
      generatedLine?: number;
      generatedColumn?: number;
      originalSource?: string;
      originalLine?: number;
      originalColumn?: number;
      name?: string;
    };
    /**
     * @example
     * ```ts
     * import { SourceMap } from "node:module";
     *
     * const map = new SourceMap({ version: 3, sources: ["x.ts"], names: [], mappings: "AAAA" });
     * console.log(map.findOrigin(1, 1));
     * ```
     * @since 0.0.0-alpha.24
     */
    findOrigin(line: number, column: number): {
      name?: string;
      fileName?: string;
      lineNumber?: number;
      columnNumber?: number;
    };
  }

  /** Frozen compile-cache status constants. @since 0.0.0-alpha.24 */
  export const constants: Readonly<{
    compileCacheStatus: Readonly<{
      FAILED: 0;
      ENABLED: 1;
      ALREADY_ENABLED: 2;
      DISABLED: 3;
    }>;
  }>;

  /**
   * Enable the compile cache rooted at `cacheDir` (or the OS temp
   * directory). VaelJS tracks the cache directory state; compiled output
   * itself is not persisted between processes.
   *
   * @param cacheDir Optional cache directory.
   * @returns `{ status, directory }` using `constants.compileCacheStatus`.
   * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `cacheDir` is not a string.
   * @example
   * ```ts
   * import { enableCompileCache } from "node:module";
   *
   * console.log(enableCompileCache());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function enableCompileCache(cacheDir?: string): { status: number; directory: string };
  /**
   * Remove cached entries under the compile-cache directory.
   *
   * @example
   * ```ts
   * import { flushCompileCache } from "node:module";
   *
   * flushCompileCache();
   * ```
   * @since 0.0.0-alpha.24
   */
  export function flushCompileCache(): void;
  /**
   * Active compile-cache directory, or `undefined` when not enabled.
   *
   * @example
   * ```ts
   * import { getCompileCacheDir } from "node:module";
   *
   * console.log(getCompileCacheDir());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function getCompileCacheDir(): string | undefined;

  /**
   * This runtime registers no source maps, so this always returns
   * `undefined`.
   *
   * @example
   * ```ts
   * import { findSourceMap } from "node:module";
   *
   * console.log(findSourceMap("app.js"));
   * ```
   * @since 0.0.0-alpha.24
   */
  export function findSourceMap(filename: string): undefined;

  /**
   * Current source-map support state (`enabled` mirrors
   * `process.sourceMapsEnabled`).
   *
   * @example
   * ```ts
   * import { getSourceMapsSupport } from "node:module";
   *
   * console.log(getSourceMapsSupport());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function getSourceMapsSupport(): Readonly<{
    enabled: boolean;
    nodeModules: boolean;
    generatedCode: boolean;
  }>;
  /**
   * Toggle `process.sourceMapsEnabled`.
   *
   * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `enabled` is not a boolean.
   * @example
   * ```ts
   * import { setSourceMapsSupport } from "node:module";
   *
   * setSourceMapsSupport(true);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function setSourceMapsSupport(enabled: boolean): void;

  /**
   * Erase TypeScript types from `code` (erasable syntax only), preserving
   * source positions. Non-erasable syntax (enums, namespaces, parameter
   * properties) throws.
   *
   * @param code TypeScript source text.
   * @param options `{ mode: "strip", sourceUrl?: string }`; `mode` must be `"strip"`.
   * @returns Stripped JavaScript (with a trailing `sourceURL` comment when
   * `options.sourceUrl` is given).
   * @throws {TypeError} `ERR_INVALID_ARG_TYPE` for non-string input.
   * @throws {SyntaxError} `ERR_INVALID_TYPESCRIPT_SYNTAX` or
   * `ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX` from the stripper.
   * @example
   * ```ts
   * import { stripTypeScriptTypes } from "node:module";
   *
   * console.log(stripTypeScriptTypes("const x: number = 1;"));
   * ```
   * @since 0.0.0-alpha.24
   */
  export function stripTypeScriptTypes(
    code: string,
    options?: { mode?: "strip"; sourceUrl?: string; sourceMap?: boolean },
  ): string;

  /**
   * Register an ESM loader hooks module. Not implemented: VaelJS loaders
   * do not run user resolution/load hooks.
   *
   * @throws {Error} `ERR_NOT_IMPLEMENTED` always.
   * @example
   * ```ts
   * import { register } from "node:module";
   *
   * register("./hooks.mjs", import.meta.url);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function register(specifier: string | import("node:url").URL, options?: unknown): void;
  /**
   * Register synchronous loader hooks. Not implemented: VaelJS loaders do
   * not run user resolution/load hooks.
   *
   * @throws {Error} `ERR_NOT_IMPLEMENTED` always.
   * @example
   * ```ts
   * import { registerHooks } from "node:module";
   *
   * registerHooks({ resolve: (specifier, context, nextResolve) => nextResolve(specifier, context) });
   * ```
   * @since 0.0.0-alpha.24
   */
  export function registerHooks(hooks: {
    resolve?: (specifier: string, context: unknown, nextResolve: unknown) => unknown;
    load?: (url: string, context: unknown, nextLoad: unknown) => unknown;
  }): void;

  /**
   * Execute the main entry module. Not implemented: this runtime always
   * runs its entry through the CLI/embedding host.
   *
   * @throws {Error} `ERR_NOT_IMPLEMENTED` always.
   * @example
   * ```ts
   * import { runMain } from "node:module";
   *
   * runMain();
   * ```
   * @since 0.0.0-alpha.24
   */
  export function runMain(): void;

  /**
   * Recompute global lookup paths. VaelJS ignores `NODE_PATH`, so this is a no-op.
   *
   * @example
   * ```ts
   * import { _initPaths } from "node:module";
   *
   * _initPaths();
   * ```
   * @since 0.0.0-alpha.24
   */
  export function _initPaths(): void;
  /**
   * Load `request` through this runtime's builtin/confined-CJS machinery.
   * Built-ins resolve directly; other requests delegate to the parent
   * module's loader when present.
   *
   * @example
   * ```ts
   * import { _load } from "node:module";
   *
   * console.log(_load("node:path"));
   * ```
   * @since 0.0.0-alpha.24
   */
  export function _load(request: string, parent?: Module | null, isMain?: boolean): unknown;
  /** Mutable resolution cache object (compat surface). @since 0.0.0-alpha.24 */
  export const _pathCache: Record<string, string>;
  /**
   * Preload modules before the main entry. Not implemented.
   *
   * @throws {Error} `ERR_NOT_IMPLEMENTED` always.
   * @example
   * ```ts
   * import { _preloadModules } from "node:module";
   *
   * _preloadModules(["./setup.mjs"]);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function _preloadModules(modules: string[]): void;
  /**
   * Lookup paths for `request` from `parent`: `null` for built-ins,
   * `["."]` for relative requests, otherwise the parent's `node_modules`
   * chain plus global roots.
   *
   * @example
   * ```ts
   * import { _resolveLookupPaths } from "node:module";
   *
   * console.log(_resolveLookupPaths("./x.js", null));
   * ```
   * @since 0.0.0-alpha.24
   */
  export function _resolveLookupPaths(request: string, parent?: Module | null): string[] | null;

  /**
   * Default export: the `Module` constructor with all `node:module` helpers attached.
   *
   * @since 0.0.0-alpha.2
   */
  export default Module;
}
