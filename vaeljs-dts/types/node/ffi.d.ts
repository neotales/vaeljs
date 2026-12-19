/**
 * Native C ABI access (`node:ffi`).
 *
 * `node:ffi` is prefix-only: import `"node:ffi"`, never `"ffi"`. It is enabled
 * by default on native `vjs` and `vjs-lite` builds and is unavailable on
 * `wasm32` or in a build compiled without the `node-ffi` Cargo feature.
 *
 * This module is an explicitly unsafe capability. Loading a shared library
 * runs native initialization code and calling an arbitrary address can violate
 * memory safety. VaelJS bounds open libraries (64), active callbacks (256),
 * and byte transfers (64 MiB) and rejects null pointers, but it cannot prove
 * that a non-null pointer refers to a live allocation. Unregistered callback
 * slots are pooled per signature for reuse, so lifetime registration count
 * alone does not exhaust the active-callback cap. A `DynamicLibrary` that
 * becomes unreachable is closed by a finalizer when collected; explicitly
 * closing is still preferred for deterministic unloading.
 *
 * Errors carry `error.code`:
 *
 * - `ERR_CONSTRUCT_CALL_REQUIRED`: `DynamicLibrary` called without `new`.
 * - `ERR_INVALID_ARG_TYPE`: wrong library path, symbol, callback, or view type.
 * - `ERR_INVALID_ARG_VALUE`: unknown FFI type, `0n` function pointer, or bad
 *   callback argument/return.
 * - `ERR_OUT_OF_RANGE`: integer overflow, byte-cap, or `export*` length error.
 * - `ERR_FFI_CALL_FAILED`: `dlopen`, `dlsym`, or libffi failure.
 * - `ERR_FFI_LIBRARY_CLOSED`: use after `close()`.
 * - `ERR_FFI_INVALID_POINTER`: a null pointer was dereferenced.
 * - `ERR_ACCESS_DENIED`: runtime policy denied native FFI.
 * - `ERR_NOT_IMPLEMENTED`: `getCurrentEventLoop()` (no libuv).
 *
 * @example
 * ```ts
 * import { DynamicLibrary } from "node:ffi";
 *
 * const lib = new DynamicLibrary(null);
 * const strlen = lib.getFunction("strlen", {
 *   arguments: ["string"],
 *   return: "int32",
 * });
 * console.log(strlen("vaeljs")); // 6
 * lib.close();
 * ```
 *
 * @since 0.0.0-alpha.17
 */
declare module "node:ffi" {
  /**
   * A C ABI type name accepted by `FfiSignature`.
   *
   * @since 0.0.0-alpha.17
   */
  export type FfiType =
    | "void"
    | "pointer"
    | "buffer"
    | "arraybuffer"
    | "function"
    | "bool"
    | "char"
    | "string"
    | "float"
    | "double"
    | "int8"
    | "uint8"
    | "int16"
    | "uint16"
    | "int32"
    | "uint32"
    | "int64"
    | "uint64"
    | "float32"
    | "float64";

  /**
   * Short aliases accepted by the runtime (`ptr` for `pointer`, `i32` for
   * `int32`, …) in addition to the canonical [`FfiType`] names.
   *
   * @since 0.0.0-alpha.24
   */
  export type FfiTypeAlias =
    | "ptr"
    | "str"
    | "i8"
    | "u8"
    | "i16"
    | "u16"
    | "i32"
    | "u32"
    | "i64"
    | "u64"
    | "f32"
    | "f64";

  /**
   * A function signature. `return` defaults to `"void"` when omitted.
   *
   * `void` is not a valid argument type; use an empty `arguments` array for a
   * no-argument function.
   *
   * @example
   * ```ts
   * const signature = { arguments: ["int32", "int32"], return: "int32" } as const;
   * ```
   * @since 0.0.0-alpha.17
   */
  export interface FfiSignature {
    readonly arguments: readonly (FfiType | FfiTypeAlias)[];
    readonly return?: FfiType | FfiTypeAlias;
  }

  /**
   * A definition map accepted by `getFunctions`, `getSymbols`, and `dlopen`.
   *
   * @example
   * ```ts
   * const definitions = { strlen: { arguments: ["string"], return: "int32" } };
   * ```
   * @since 0.0.0-alpha.17
   */
  export interface FfiDefinitions {
    readonly [name: string]: FfiSignature;
  }

  /**
   * An opened shared library or the current process symbol namespace.
   *
   * `path` is `null` for `new DynamicLibrary(null)`.
   *
   * @example
   * ```ts
   * import { DynamicLibrary } from "node:ffi";
   * const lib = new DynamicLibrary(null);
   * lib.close();
   * ```
   * @since 0.0.0-alpha.17
   */
  export class DynamicLibrary {
    /**
     * Open a shared library, or the current process symbol namespace when
     * `path` is `null`.
     *
     * Throws `ERR_INVALID_ARG_TYPE` for a non-string/non-null path,
     * `ERR_FFI_CALL_FAILED` when the loader refuses the image, and
     * `ERR_ACCESS_DENIED` when runtime policy denies native FFI.
     *
     * @example
     * ```ts
     * import { DynamicLibrary } from "node:ffi";
     * const lib = new DynamicLibrary(null);
     * lib.close();
     * ```
     * @since 0.0.0-alpha.17
     */
    constructor(path: string | null);

    /**
     * The path passed to the constructor (`null` for the process namespace).
     *
     * @example
     * ```ts
     * const path = new DynamicLibrary(null).path;
     * ```
     * @since 0.0.0-alpha.17
     */
    readonly path: string | null;

    /**
     * Cached symbol pointers keyed by symbol name.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const pointer = lib.symbols.strlen;
     * ```
     * @since 0.0.0-alpha.17
     */
    readonly symbols: Readonly<Record<string, bigint>>;

    /**
     * Cached function wrappers created by this library.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const functions = lib.functions;
     * ```
     * @since 0.0.0-alpha.17
     */
    readonly functions: Readonly<Record<string, (...args: unknown[]) => unknown>>;

    /**
     * Close the library and invalidate this handle.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * lib.close();
     * ```
     * @since 0.0.0-alpha.17
     */
    close(): void;

    /**
     * `close()` for `using` declarations.
     *
     * @example
     * ```ts
     * using lib = new DynamicLibrary(null);
     * ```
     * @since 0.0.0-alpha.17
     */
    [Symbol.dispose](): void;

    /**
     * Resolve one symbol to a native function/object address.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const pointer = lib.getSymbol("strlen");
     * ```
     * @since 0.0.0-alpha.17
     */
    getSymbol(name: string): bigint;

    /**
     * Resolve several symbols and optionally cache their signatures.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const symbols = lib.getSymbols();
     * ```
     * @since 0.0.0-alpha.17
     */
    getSymbols(definitions?: FfiDefinitions): Readonly<Record<string, bigint>>;

    /**
     * Resolve and wrap one function, caching the wrapper by name.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const strlen = lib.getFunction("strlen", { arguments: ["string"], return: "int32" });
     * ```
     * @since 0.0.0-alpha.17
     */
    getFunction(name: string, signature: FfiSignature): (...args: unknown[]) => unknown;

    /**
     * Wrap an arbitrary function pointer.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const fn = lib.toFunction(lib.getSymbol("strlen"), {
     *   arguments: ["string"],
     *   return: "int32",
     * });
     * ```
     * @since 0.0.0-alpha.17
     */
    toFunction(pointer: bigint, signature: FfiSignature): (...args: unknown[]) => unknown;

    /**
     * Resolve and wrap several functions.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const functions = lib.getFunctions();
     * ```
     * @since 0.0.0-alpha.17
     */
    getFunctions(definitions?: FfiDefinitions): Readonly<Record<string, (...args: unknown[]) => unknown>>;

    /**
     * Register a JavaScript function as a native libffi closure.
     *
     * The callback runs on the thread that registered it. A foreign-thread
     * call returns zeroed storage and never enters the JavaScript engine.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const pointer = lib.registerCallback(
     *   { arguments: ["pointer", "pointer"], return: "int32" },
     *   () => 0,
     * );
     * ```
     * @since 0.0.0-alpha.17
     */
    registerCallback(signature: FfiSignature, fn: (...args: unknown[]) => unknown): bigint;

    /**
     * Unregister a callback and invalidate its pointer.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const pointer = lib.registerCallback({ arguments: [], return: "void" }, () => {});
     * lib.unregisterCallback(pointer);
     * ```
     * @since 0.0.0-alpha.17
     */
    unregisterCallback(pointer: bigint): void;

    /**
     * Keep the event loop alive while the callback is registered.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const pointer = lib.registerCallback({ arguments: [], return: "void" }, () => {});
     * lib.refCallback(pointer);
     * ```
     * @since 0.0.0-alpha.17
     */
    refCallback(pointer: bigint): void;

    /**
     * Allow the event loop to exit while the callback remains registered.
     *
     * @example
     * ```ts
     * const lib = new DynamicLibrary(null);
     * const pointer = lib.registerCallback({ arguments: [], return: "void" }, () => {});
     * lib.unrefCallback(pointer);
     * ```
     * @since 0.0.0-alpha.17
     */
    unrefCallback(pointer: bigint): void;
  }

  /**
   * A `dlopen` result.
   *
   * @example
   * ```ts
   * import { dlopen } from "node:ffi";
   * const opened = dlopen(null);
   * opened[Symbol.dispose]();
   * ```
   * @since 0.0.0-alpha.17
   */
  export interface FfiDlopenResult {
    readonly lib: DynamicLibrary;
    readonly functions: Readonly<Record<string, (...args: unknown[]) => unknown>>;

    /**
     * Close the opened library.
     *
     * @example
     * ```ts
     * const opened = dlopen(null);
     * opened[Symbol.dispose]();
     * ```
     * @since 0.0.0-alpha.17
     */
    [Symbol.dispose](): void;
  }

  /**
   * Open a library and optionally resolve a function set.
   *
   * @example
   * ```ts
   * import { dlopen } from "node:ffi";
   * const opened = dlopen(null);
   * opened[Symbol.dispose]();
   * ```
   * @since 0.0.0-alpha.17
   */
  export function dlopen(path: string | null, definitions?: FfiDefinitions): FfiDlopenResult;

  /**
   * Close a library handle.
   *
   * @example
   * ```ts
   * import { dlclose, dlopen } from "node:ffi";
   * const opened = dlopen(null);
   * dlclose(opened.lib);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function dlclose(handle: DynamicLibrary): void;

  /**
   * Resolve a symbol from a library handle.
   *
   * @example
   * ```ts
   * import { dlsym, dlopen } from "node:ffi";
   * const opened = dlopen(null);
   * const pointer = dlsym(opened.lib, "strlen");
   * ```
   * @since 0.0.0-alpha.17
   */
  export function dlsym(handle: DynamicLibrary, symbol: string): bigint;

  /**
   * Copy an `ArrayBuffer` into a native address.
   *
   * @example
   * ```ts
   * import { exportArrayBuffer } from "node:ffi";
   * exportArrayBuffer(new Uint8Array([1, 2, 3]).buffer, 1n, 3);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function exportArrayBuffer(source: ArrayBuffer, data: bigint, len: number): void;

  /**
   * Copy an `ArrayBufferView` into a native address.
   *
   * @example
   * ```ts
   * import { exportArrayBufferView } from "node:ffi";
   * exportArrayBufferView(new Uint8Array([1, 2, 3]), 1n, 3);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function exportArrayBufferView(source: ArrayBufferView, data: bigint, len: number): void;

  /**
   * Encode a string with a trailing NUL and copy it into a native address.
   *
   * @example
   * ```ts
   * import { exportString } from "node:ffi";
   * exportString("vaeljs", 1n, 7);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function exportString(
    source: string,
    data: bigint,
    len: number,
    encoding?: string,
  ): void;

  /**
   * Copy a `Buffer` into a native address.
   *
   * @example
   * ```ts
   * import { exportBuffer } from "node:ffi";
   * exportBuffer(Buffer.from([1, 2, 3]), 1n, 3);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function exportBuffer(source: Buffer, data: bigint, len: number): void;

  /**
   * Read a signed 8-bit integer.
   *
   * @example
   * ```ts
   * import { getInt8 } from "node:ffi";
   * const value = getInt8(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getInt8(pointer: bigint, offset?: number): number;

  /**
   * Read an unsigned 8-bit integer.
   *
   * @example
   * ```ts
   * import { getUint8 } from "node:ffi";
   * const value = getUint8(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getUint8(pointer: bigint, offset?: number): number;

  /**
   * Read a signed 16-bit integer.
   *
   * @example
   * ```ts
   * import { getInt16 } from "node:ffi";
   * const value = getInt16(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getInt16(pointer: bigint, offset?: number): number;

  /**
   * Read an unsigned 16-bit integer.
   *
   * @example
   * ```ts
   * import { getUint16 } from "node:ffi";
   * const value = getUint16(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getUint16(pointer: bigint, offset?: number): number;

  /**
   * Read a signed 32-bit integer.
   *
   * @example
   * ```ts
   * import { getInt32 } from "node:ffi";
   * const value = getInt32(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getInt32(pointer: bigint, offset?: number): number;

  /**
   * Read an unsigned 32-bit integer.
   *
   * @example
   * ```ts
   * import { getUint32 } from "node:ffi";
   * const value = getUint32(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getUint32(pointer: bigint, offset?: number): number;

  /**
   * Read a signed 64-bit integer as a `bigint`.
   *
   * @example
   * ```ts
   * import { getInt64 } from "node:ffi";
   * const value = getInt64(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getInt64(pointer: bigint, offset?: number): bigint;

  /**
   * Read an unsigned 64-bit integer as a `bigint`.
   *
   * @example
   * ```ts
   * import { getUint64 } from "node:ffi";
   * const value = getUint64(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getUint64(pointer: bigint, offset?: number): bigint;

  /**
   * Read an `f32`.
   *
   * @example
   * ```ts
   * import { getFloat32 } from "node:ffi";
   * const value = getFloat32(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getFloat32(pointer: bigint, offset?: number): number;

  /**
   * Read an `f64`.
   *
   * @example
   * ```ts
   * import { getFloat64 } from "node:ffi";
   * const value = getFloat64(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getFloat64(pointer: bigint, offset?: number): number;

  /**
   * Write a signed 8-bit integer.
   *
   * @example
   * ```ts
   * import { setInt8 } from "node:ffi";
   * setInt8(1n, 0, -7);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setInt8(pointer: bigint, offset: number, value: number): void;

  /**
   * Write an unsigned 8-bit integer.
   *
   * @example
   * ```ts
   * import { setUint8 } from "node:ffi";
   * setUint8(1n, 0, 250);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setUint8(pointer: bigint, offset: number, value: number): void;

  /**
   * Write a signed 16-bit integer.
   *
   * @example
   * ```ts
   * import { setInt16 } from "node:ffi";
   * setInt16(1n, 0, -1234);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setInt16(pointer: bigint, offset: number, value: number): void;

  /**
   * Write an unsigned 16-bit integer.
   *
   * @example
   * ```ts
   * import { setUint16 } from "node:ffi";
   * setUint16(1n, 0, 65000);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setUint16(pointer: bigint, offset: number, value: number): void;

  /**
   * Write a signed 32-bit integer.
   *
   * @example
   * ```ts
   * import { setInt32 } from "node:ffi";
   * setInt32(1n, 0, -123456);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setInt32(pointer: bigint, offset: number, value: number): void;

  /**
   * Write an unsigned 32-bit integer.
   *
   * @example
   * ```ts
   * import { setUint32 } from "node:ffi";
   * setUint32(1n, 0, 4000000000);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setUint32(pointer: bigint, offset: number, value: number): void;

  /**
   * Write a signed 64-bit integer.
   *
   * @example
   * ```ts
   * import { setInt64 } from "node:ffi";
   * setInt64(1n, 0, -9000000000n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setInt64(pointer: bigint, offset: number, value: bigint | number): void;

  /**
   * Write an unsigned 64-bit integer.
   *
   * @example
   * ```ts
   * import { setUint64 } from "node:ffi";
   * setUint64(1n, 0, 18446744073709551615n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setUint64(pointer: bigint, offset: number, value: bigint | number): void;

  /**
   * Write an `f32`.
   *
   * @example
   * ```ts
   * import { setFloat32 } from "node:ffi";
   * setFloat32(1n, 0, 1.5);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setFloat32(pointer: bigint, offset: number, value: number): void;

  /**
   * Write an `f64`.
   *
   * @example
   * ```ts
   * import { setFloat64 } from "node:ffi";
   * setFloat64(1n, 0, -2.25);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function setFloat64(pointer: bigint, offset: number, value: number): void;

  /**
   * Read a NUL-terminated UTF-8 C string, or `null` for `0n`.
   *
   * @example
   * ```ts
   * import { toString } from "node:ffi";
   * const text = toString(1n);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function toString(pointer: bigint): string | null;

  /**
   * Create an `ArrayBuffer` over a native range.
   *
   * `copy` defaults to `true`. With `copy: false`, the returned buffer aliases
   * native memory and the caller must keep that allocation alive; QuickJS uses
   * a no-op free callback and V8 uses a non-owning backing store.
   *
   * @example
   * ```ts
   * import { toArrayBuffer } from "node:ffi";
   * const buffer = toArrayBuffer(1n, 4, true);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function toArrayBuffer(pointer: bigint, length: number, copy?: boolean): ArrayBuffer;

  /**
   * Create a `Buffer` over a native range.
   *
   * @example
   * ```ts
   * import { toBuffer } from "node:ffi";
   * const buffer = toBuffer(1n, 4, true);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function toBuffer(pointer: bigint, length: number, copy?: boolean): Buffer;

  /**
   * Return the native data pointer of a `Buffer`, `ArrayBuffer`, or view.
   *
   * @example
   * ```ts
   * import { getRawPointer } from "node:ffi";
   * const pointer = getRawPointer(Buffer.from([1, 2, 3]));
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getRawPointer(
    source: Buffer | ArrayBuffer | SharedArrayBuffer | ArrayBufferView,
  ): bigint;

  /**
   * Always throws `ERR_NOT_IMPLEMENTED`.
   *
   * VaelJS has no `uv_loop_t*`; returning a dummy pointer would be unsafe.
   *
   * @example
   * ```ts
   * import { getCurrentEventLoop } from "node:ffi";
   * getCurrentEventLoop(); // throws ERR_NOT_IMPLEMENTED
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getCurrentEventLoop(): never;

  /**
   * Shared-library suffix for the current platform: `"dll"`, `"dylib"`, or `"so"`.
   *
   * @example
   * ```ts
   * import { suffix } from "node:ffi";
   * console.log(suffix);
   * ```
   * @since 0.0.0-alpha.17
   */
  export const suffix: "dll" | "dylib" | "so";

  /**
   * Frozen null-prototype map of the 20 canonical type names.
   *
   * @example
   * ```ts
   * import { types } from "node:ffi";
   * console.log(types.INT_32);
   * ```
   * @since 0.0.0-alpha.17
   */
  export const types: Readonly<{
    VOID: "void";
    POINTER: "pointer";
    BUFFER: "buffer";
    ARRAY_BUFFER: "arraybuffer";
    FUNCTION: "function";
    BOOL: "bool";
    CHAR: "char";
    STRING: "string";
    FLOAT: "float";
    DOUBLE: "double";
    INT_8: "int8";
    UINT_8: "uint8";
    INT_16: "int16";
    UINT_16: "uint16";
    INT_32: "int32";
    UINT_32: "uint32";
    INT_64: "int64";
    UINT_64: "uint64";
    FLOAT_32: "float32";
    FLOAT_64: "float64";
  }>;

  /**
   * The default export is the module namespace object.
   *
   * @example
   * ```ts
   * import ffi from "node:ffi";
   * console.log(ffi.suffix);
   * ```
   * @since 0.0.0-alpha.17
   */
  const ffi: {
    DynamicLibrary: typeof DynamicLibrary;
    dlopen: typeof dlopen;
    dlclose: typeof dlclose;
    dlsym: typeof dlsym;
    exportArrayBuffer: typeof exportArrayBuffer;
    exportArrayBufferView: typeof exportArrayBufferView;
    exportString: typeof exportString;
    exportBuffer: typeof exportBuffer;
    getInt8: typeof getInt8;
    getUint8: typeof getUint8;
    getInt16: typeof getInt16;
    getUint16: typeof getUint16;
    getInt32: typeof getInt32;
    getUint32: typeof getUint32;
    getInt64: typeof getInt64;
    getUint64: typeof getUint64;
    getFloat32: typeof getFloat32;
    getFloat64: typeof getFloat64;
    getCurrentEventLoop: typeof getCurrentEventLoop;
    getRawPointer: typeof getRawPointer;
    setInt8: typeof setInt8;
    setUint8: typeof setUint8;
    setInt16: typeof setInt16;
    setUint16: typeof setUint16;
    setInt32: typeof setInt32;
    setUint32: typeof setUint32;
    setInt64: typeof setInt64;
    setUint64: typeof setUint64;
    setFloat32: typeof setFloat32;
    setFloat64: typeof setFloat64;
    suffix: typeof suffix;
    toString: typeof toString;
    toArrayBuffer: typeof toArrayBuffer;
    toBuffer: typeof toBuffer;
    types: typeof types;
  };
  export default ffi;
}
