/**
 * Synchronous JavaScript compilation and execution. QuickJS also supports fresh
 * same-heap realms; V8 rejects cross-realm operations with `ERR_NOT_IMPLEMENTED`.
 * This is not a security sandbox. Objects and callbacks carry their own authority.
 * @since 0.0.0-alpha.15
 */
declare module "node:vm" {
  import type { Buffer } from "node:buffer";

  export interface ContextOptions {
    name?: string;
    origin?: string;
    /** Restrictions that cannot be enforced are rejected. */
    codeGeneration?: { strings?: boolean; wasm?: boolean };
    /** Recognized but not implemented. */
    microtaskMode?: "afterEvaluate";
  }

  export interface ScriptOptions {
    /** Display name in `error.vmLocation`; never used for module resolution. */
    filename?: string;
    lineOffset?: number;
    columnOffset?: number;
    /** Set to false to omit VM source coordinates on thrown errors. */
    displayErrors?: boolean;
    /** Accepted but never deserialized. */
    cachedData?: Uint8Array;
    /** Recognized but does not grant a module loader. */
    importModuleDynamically?: typeof constants.USE_MAIN_CONTEXT_DEFAULT_LOADER;
  }

  export interface RunningScriptOptions {
    /** Synchronous deadline in milliseconds (integer, 1 through 4294967295). */
    timeout?: number;
    displayErrors?: boolean;
    /** `true` throws `ERR_NOT_IMPLEMENTED`. */
    breakOnSigint?: boolean;
  }

  export interface RunningScriptInNewContextOptions extends RunningScriptOptions {
    contextName?: string;
    contextOrigin?: string;
    contextCodeGeneration?: ContextOptions["codeGeneration"];
    microtaskMode?: ContextOptions["microtaskMode"];
  }

  export interface CompileFunctionOptions extends ScriptOptions {
    parsingContext?: object;
    /** V8 only; QuickJS accepts an empty array. */
    contextExtensions?: object[];
  }

  export const constants: {
    readonly DONT_CONTEXTIFY: unique symbol;
    readonly USE_MAIN_CONTEXT_DEFAULT_LOADER: unique symbol;
  };

  /** Compile immediately without executing the source. */
  export class Script {
    /** @example
     * ```ts
     * import { Script } from "node:vm";
     * const script = new Script("40 + 2");
     * ```
     */
    constructor(code: string, options?: ScriptOptions | string);
    readonly cachedDataRejected?: true;
    /** @example
     * ```ts
     * import { Script } from "node:vm";
     * new Script("40 + 2").runInThisContext({ timeout: 100 });
     * ```
     */
    runInThisContext(options?: RunningScriptOptions): any;
    /** @example
     * ```ts
     * import { Script, createContext } from "node:vm";
     * new Script("n + 1").runInContext(createContext({ n: 41 })); // QuickJS
     * ```
     */
    runInContext(context: object, options?: RunningScriptOptions): any;
    /**
     * Each new QuickJS context uses one of 32 lifetime realm slots per runtime,
     * even if the script throws. Once exhausted, new contexts throw
     * `ERR_VM_CONTEXT_LIMIT`. Use `createContext` and `runInContext` to reuse a context.
     * @example
     * ```ts
     * import { Script } from "node:vm";
     * new Script("n + 1").runInNewContext({ n: 41 }); // QuickJS
     * ```
     */
    runInNewContext(
      sandbox?: object | typeof constants.DONT_CONTEXTIFY,
      options?: RunningScriptInNewContextOptions,
    ): any;
    /** Returns a fresh, empty Buffer.
     * @example
     * ```ts
     * import { Script } from "node:vm";
     * new Script("1").createCachedData().length; // 0
     * ```
     */
    createCachedData(): Buffer;
  }

  /** @example
   * ```ts
   * import { createScript } from "node:vm";
   * const script = createScript("40 + 2");
   * ```
   */
  export function createScript(code: string, options?: ScriptOptions | string): Script;
  /** Returns the same sandbox. QuickJS only; 32 lifetime realms per runtime.
   * @example
   * ```ts
   * import { createContext } from "node:vm";
   * const sandbox = createContext({ n: 41 }); // QuickJS
   * ```
   */
  export function createContext<T extends object>(sandbox: T, options?: ContextOptions): T;
  /** @example
   * ```ts
   * import { constants, createContext } from "node:vm";
   * const global = createContext(constants.DONT_CONTEXTIFY); // QuickJS
   * ```
   */
  export function createContext(sandbox?: typeof constants.DONT_CONTEXTIFY, options?: ContextOptions): object;
  /** @example
   * ```ts
   * import { isContext } from "node:vm";
   * isContext({}); // false
   * ```
   */
  export function isContext(value: object): boolean;
  /** @example
   * ```ts
   * import { runInThisContext } from "node:vm";
   * runInThisContext("40 + 2", { timeout: 100 });
   * ```
   */
  export function runInThisContext(code: string, options?: (ScriptOptions & RunningScriptOptions) | string): any;
  /** @example
   * ```ts
   * import { createContext, runInContext } from "node:vm";
   * runInContext("n + 1", createContext({ n: 41 })); // QuickJS
   * ```
   */
  export function runInContext(
    code: string,
    context: object,
    options?: (ScriptOptions & RunningScriptOptions) | string,
  ): any;
  /**
   * Each new QuickJS context uses one of 32 lifetime realm slots per runtime,
   * even if the script throws. Once exhausted, new contexts throw
   * `ERR_VM_CONTEXT_LIMIT`. Use `createContext` and `runInContext` to reuse a context.
   * @example
   * ```ts
   * import { runInNewContext } from "node:vm";
   * runInNewContext("n + 1", { n: 41 }); // QuickJS
   * ```
   */
  export function runInNewContext(
    code: string,
    sandbox?: object | typeof constants.DONT_CONTEXTIFY,
    options?: (ScriptOptions & RunningScriptInNewContextOptions) | string,
  ): any;
  /** @example
   * ```ts
   * import { compileFunction } from "node:vm";
   * compileFunction("return n + 1", ["n"])(41);
   * ```
   */
  export function compileFunction(
    code: string,
    params?: string[],
    options?: CompileFunctionOptions,
  ): (...args: any[]) => any;

  const vm: {
    Script: typeof Script;
    createScript: typeof createScript;
    createContext: typeof createContext;
    isContext: typeof isContext;
    runInContext: typeof runInContext;
    runInNewContext: typeof runInNewContext;
    runInThisContext: typeof runInThisContext;
    compileFunction: typeof compileFunction;
    constants: typeof constants;
  };
  export default vm;
}
