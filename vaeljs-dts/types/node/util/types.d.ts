/**
 * Node-compatible runtime type-checking predicates (`node:util/types`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { isDate, isMap, isUint8Array } from "node:util/types";
 *
 * console.log(isDate(new Date())); // true
 * console.log(isMap(new Map())); // true
 * console.log(isUint8Array(new Uint8Array(4))); // true
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:util/types" {
  /**
   * Return `true` if `value` is an `ArrayBuffer` or `SharedArrayBuffer`.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is an `ArrayBuffer` or `SharedArrayBuffer`.
   * @example
   * ```ts
   * import { isAnyArrayBuffer } from "node:util/types";
   *
   * console.log(isAnyArrayBuffer(new ArrayBuffer(8))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isAnyArrayBuffer(value: unknown): value is ArrayBufferLike;
  /**
   * Return `true` if `value` is an `arguments` object.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is an `arguments` object.
   * @example
   * ```ts
   * import { isArgumentsObject } from "node:util/types";
   *
   * function inspectArgs(..._args: unknown[]) {
   *   console.log(isArgumentsObject(arguments)); // true
   * }
   * inspectArgs(1, 2);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isArgumentsObject(value: unknown): boolean;
  /**
   * Return `true` if `value` is an `ArrayBuffer` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is an `ArrayBuffer`.
   * @example
   * ```ts
   * import { isArrayBuffer } from "node:util/types";
   *
   * console.log(isArrayBuffer(new ArrayBuffer(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isArrayBuffer(value: unknown): value is ArrayBuffer;
  /**
   * Return `true` if `value` is an `ArrayBufferView` (`TypedArray` or `DataView`).
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is an `ArrayBufferView`.
   * @example
   * ```ts
   * import { isArrayBufferView } from "node:util/types";
   *
   * console.log(isArrayBufferView(new Uint8Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isArrayBufferView(value: unknown): value is ArrayBufferView;
  /**
   * Return `true` if `value` is an `async` function.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is an async function.
   * @example
   * ```ts
   * import { isAsyncFunction } from "node:util/types";
   *
   * console.log(isAsyncFunction(async () => {})); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isAsyncFunction(value: unknown): boolean;
  /**
   * Return `true` if `value` is a `BigInt64Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `BigInt64Array`.
   * @example
   * ```ts
   * import { isBigInt64Array } from "node:util/types";
   *
   * console.log(isBigInt64Array(new BigInt64Array(2))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isBigInt64Array(value: unknown): value is BigInt64Array;
  /**
   * Return `true` if `value` is a `BigUint64Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `BigUint64Array`.
   * @example
   * ```ts
   * import { isBigUint64Array } from "node:util/types";
   *
   * console.log(isBigUint64Array(new BigUint64Array(2))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isBigUint64Array(value: unknown): value is BigUint64Array;
  /**
   * Return `true` if `value` is a boxed `Boolean` object.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Boolean` object wrapper.
   * @example
   * ```ts
   * import { isBooleanObject } from "node:util/types";
   *
   * console.log(isBooleanObject(new Boolean(true))); // true
   * console.log(isBooleanObject(true)); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isBooleanObject(value: unknown): boolean;
  /**
   * Return `true` if `value` is any boxed primitive object (`Boolean`, `Number`, `String`, `Symbol`, `BigInt`).
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a boxed primitive object.
   * @example
   * ```ts
   * import { isBoxedPrimitive } from "node:util/types";
   *
   * console.log(isBoxedPrimitive(new Number(42))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isBoxedPrimitive(value: unknown): boolean;
  /**
   * Return `true` if `value` is a `DataView` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `DataView`.
   * @example
   * ```ts
   * import { isDataView } from "node:util/types";
   *
   * console.log(isDataView(new DataView(new ArrayBuffer(8)))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isDataView(value: unknown): value is DataView;
  /**
   * Return `true` if `value` is a `Date` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Date`.
   * @example
   * ```ts
   * import { isDate } from "node:util/types";
   *
   * console.log(isDate(new Date())); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isDate(value: unknown): value is Date;
  /**
   * Return `true` if `value` is a `Float32Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Float32Array`.
   * @example
   * ```ts
   * import { isFloat32Array } from "node:util/types";
   *
   * console.log(isFloat32Array(new Float32Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isFloat32Array(value: unknown): value is Float32Array;
  /**
   * Return `true` if `value` is a `Float64Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Float64Array`.
   * @example
   * ```ts
   * import { isFloat64Array } from "node:util/types";
   *
   * console.log(isFloat64Array(new Float64Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isFloat64Array(value: unknown): value is Float64Array;
  /**
   * Return `true` if `value` is a generator function.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a generator function.
   * @example
   * ```ts
   * import { isGeneratorFunction } from "node:util/types";
   *
   * function* gen() { yield 1; }
   * console.log(isGeneratorFunction(gen)); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isGeneratorFunction(value: unknown): boolean;
  /**
   * Return `true` if `value` is a generator object returned by a generator function.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a generator object.
   * @example
   * ```ts
   * import { isGeneratorObject } from "node:util/types";
   *
   * function* gen() { yield 1; }
   * console.log(isGeneratorObject(gen())); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isGeneratorObject(value: unknown): boolean;
  /**
   * Return `true` if `value` is an `Int8Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is an `Int8Array`.
   * @example
   * ```ts
   * import { isInt8Array } from "node:util/types";
   *
   * console.log(isInt8Array(new Int8Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isInt8Array(value: unknown): value is Int8Array;
  /**
   * Return `true` if `value` is an `Int16Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is an `Int16Array`.
   * @example
   * ```ts
   * import { isInt16Array } from "node:util/types";
   *
   * console.log(isInt16Array(new Int16Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isInt16Array(value: unknown): value is Int16Array;
  /**
   * Return `true` if `value` is an `Int32Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is an `Int32Array`.
   * @example
   * ```ts
   * import { isInt32Array } from "node:util/types";
   *
   * console.log(isInt32Array(new Int32Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isInt32Array(value: unknown): value is Int32Array;
  /**
   * Return `true` if `value` is a `Map` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Map`.
   * @example
   * ```ts
   * import { isMap } from "node:util/types";
   *
   * console.log(isMap(new Map())); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isMap(value: unknown): value is Map<unknown, unknown>;
  /**
   * Return `true` if `value` is an iterator returned by a `Map` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Map` iterator.
   * @example
   * ```ts
   * import { isMapIterator } from "node:util/types";
   *
   * console.log(isMapIterator(new Map().entries())); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isMapIterator(value: unknown): boolean;
  /**
   * Return `true` if `value` is an ES module namespace object.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a module namespace object.
   * @example
   * ```ts
   * import * as typesNs from "node:util/types";
   *
   * console.log(typesNs.isModuleNamespaceObject(typesNs)); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isModuleNamespaceObject(value: unknown): boolean;
  /**
   * Return `true` if `value` is a native `Error` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a native `Error`.
   * @example
   * ```ts
   * import { isNativeError } from "node:util/types";
   *
   * console.log(isNativeError(new Error("boom"))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isNativeError(value: unknown): value is Error;
  /**
   * Return `true` if `value` is a boxed `Number` object.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Number` object wrapper.
   * @example
   * ```ts
   * import { isNumberObject } from "node:util/types";
   *
   * console.log(isNumberObject(new Number(1))); // true
   * console.log(isNumberObject(1)); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isNumberObject(value: unknown): boolean;
  /**
   * Return `true` if `value` is a native `Promise`.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Promise`.
   * @example
   * ```ts
   * import { isPromise } from "node:util/types";
   *
   * console.log(isPromise(Promise.resolve(1))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isPromise(value: unknown): value is Promise<unknown>;
  /**
   * Return `true` if `value` is a `Proxy` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Proxy`.
   * @example
   * ```ts
   * import { isProxy } from "node:util/types";
   *
   * console.log(isProxy(new Proxy({}, {}))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isProxy(value: unknown): boolean;
  /**
   * Return `true` if `value` is a `RegExp` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `RegExp`.
   * @example
   * ```ts
   * import { isRegExp } from "node:util/types";
   *
   * console.log(isRegExp(/abc/)); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isRegExp(value: unknown): value is RegExp;
  /**
   * Return `true` if `value` is a `Set` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Set`.
   * @example
   * ```ts
   * import { isSet } from "node:util/types";
   *
   * console.log(isSet(new Set([1, 2]))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isSet(value: unknown): value is Set<unknown>;
  /**
   * Return `true` if `value` is an iterator returned by a `Set` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Set` iterator.
   * @example
   * ```ts
   * import { isSetIterator } from "node:util/types";
   *
   * console.log(isSetIterator(new Set().values())); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isSetIterator(value: unknown): boolean;
  /**
   * Return `true` if `value` is a `SharedArrayBuffer` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `SharedArrayBuffer`.
   * @example
   * ```ts
   * import { isSharedArrayBuffer } from "node:util/types";
   *
   * console.log(isSharedArrayBuffer(new SharedArrayBuffer(8))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isSharedArrayBuffer(value: unknown): value is SharedArrayBuffer;
  /**
   * Return `true` if `value` is a boxed `String` object.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `String` object wrapper.
   * @example
   * ```ts
   * import { isStringObject } from "node:util/types";
   *
   * console.log(isStringObject(new String("hi"))); // true
   * console.log(isStringObject("hi")); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isStringObject(value: unknown): boolean;
  /**
   * Return `true` if `value` is a boxed `Symbol` object.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Symbol` object wrapper.
   * @example
   * ```ts
   * import { isSymbolObject } from "node:util/types";
   *
   * console.log(isSymbolObject(Object(Symbol("id")))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isSymbolObject(value: unknown): boolean;
  /**
   * Return `true` if `value` is a built-in `TypedArray` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `TypedArray`.
   * @example
   * ```ts
   * import { isTypedArray } from "node:util/types";
   *
   * console.log(isTypedArray(new Int16Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isTypedArray(value: unknown): value is ArrayBufferView;
  /**
   * Return `true` if `value` is a `Uint8Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Uint8Array`.
   * @example
   * ```ts
   * import { isUint8Array } from "node:util/types";
   *
   * console.log(isUint8Array(new Uint8Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isUint8Array(value: unknown): value is Uint8Array;
  /**
   * Return `true` if `value` is a `Uint8ClampedArray` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Uint8ClampedArray`.
   * @example
   * ```ts
   * import { isUint8ClampedArray } from "node:util/types";
   *
   * console.log(isUint8ClampedArray(new Uint8ClampedArray(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isUint8ClampedArray(value: unknown): value is Uint8ClampedArray;
  /**
   * Return `true` if `value` is a `Uint16Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Uint16Array`.
   * @example
   * ```ts
   * import { isUint16Array } from "node:util/types";
   *
   * console.log(isUint16Array(new Uint16Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isUint16Array(value: unknown): value is Uint16Array;
  /**
   * Return `true` if `value` is a `Uint32Array` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Uint32Array`.
   * @example
   * ```ts
   * import { isUint32Array } from "node:util/types";
   *
   * console.log(isUint32Array(new Uint32Array(4))); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isUint32Array(value: unknown): value is Uint32Array;
  /**
   * Return `true` if `value` is a `WeakMap` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `WeakMap`.
   * @example
   * ```ts
   * import { isWeakMap } from "node:util/types";
   *
   * console.log(isWeakMap(new WeakMap())); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isWeakMap(value: unknown): value is WeakMap<object, unknown>;
  /**
   * Return `true` if `value` is a `WeakSet` instance.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `WeakSet`.
   * @example
   * ```ts
   * import { isWeakSet } from "node:util/types";
   *
   * console.log(isWeakSet(new WeakSet())); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isWeakSet(value: unknown): value is WeakSet<object>;
  /**
   * Return `true` if `value` is a boxed `BigInt` object.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a boxed `BigInt`.
   * @example
   * ```ts
   * import { isBigIntObject } from "node:util/types";
   *
   * console.log(isBigIntObject(Object(1n))); // true
   * ```
   * @since Unreleased
   */
  export function isBigIntObject(value: unknown): boolean;
  /**
   * Return `true` if `value` is a WebCrypto `CryptoKey`.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `CryptoKey`.
   * @example
   * ```ts
   * import { isCryptoKey } from "node:util/types";
   *
   * console.log(isCryptoKey({})); // false
   * ```
   * @since Unreleased
   */
  export function isCryptoKey(value: unknown): boolean;
  /**
   * Return `true` if `value` is an external (native) object.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is external.
   * @example
   * ```ts
   * import { isExternal } from "node:util/types";
   *
   * console.log(isExternal({})); // false
   * ```
   * @since Unreleased
   */
  export function isExternal(value: unknown): boolean;
  /**
   * Return `true` if `value` is a `Float16Array`.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `Float16Array`.
   * @example
   * ```ts
   * import { isFloat16Array } from "node:util/types";
   *
   * console.log(isFloat16Array(new Float32Array(1))); // false
   * ```
   * @since Unreleased
   */
  export function isFloat16Array(value: unknown): boolean;
  /**
   * Return `true` if `value` is a `node:crypto` `KeyObject`.
   *
   * @param value Value to inspect.
   * @returns `true` if `value` is a `KeyObject`.
   * @example
   * ```ts
   * import { isKeyObject } from "node:util/types";
   *
   * console.log(isKeyObject({})); // false
   * ```
   * @since Unreleased
   */
  export function isKeyObject(value: unknown): boolean;

  /**
   * Default export mirroring `node:util/types` named predicates.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Check for ArrayBuffer or SharedArrayBuffer. @since 0.0.0-alpha.2 */
    isAnyArrayBuffer: typeof isAnyArrayBuffer;
    /** Check for arguments object. @since 0.0.0-alpha.2 */
    isArgumentsObject: typeof isArgumentsObject;
    /** Check for ArrayBuffer. @since 0.0.0-alpha.2 */
    isArrayBuffer: typeof isArrayBuffer;
    /** Check for ArrayBufferView. @since 0.0.0-alpha.2 */
    isArrayBufferView: typeof isArrayBufferView;
    /** Check for async function. @since 0.0.0-alpha.2 */
    isAsyncFunction: typeof isAsyncFunction;
    /** Check for BigInt64Array. @since 0.0.0-alpha.2 */
    isBigInt64Array: typeof isBigInt64Array;
    /** Check for BigUint64Array. @since 0.0.0-alpha.2 */
    isBigUint64Array: typeof isBigUint64Array;
    /** Check for boxed Boolean object. @since 0.0.0-alpha.2 */
    isBooleanObject: typeof isBooleanObject;
    /** Check for boxed primitive object. @since 0.0.0-alpha.2 */
    isBoxedPrimitive: typeof isBoxedPrimitive;
    /** Check for DataView. @since 0.0.0-alpha.2 */
    isDataView: typeof isDataView;
    /** Check for Date. @since 0.0.0-alpha.2 */
    isDate: typeof isDate;
    /** Check for Float32Array. @since 0.0.0-alpha.2 */
    isFloat32Array: typeof isFloat32Array;
    /** Check for Float64Array. @since 0.0.0-alpha.2 */
    isFloat64Array: typeof isFloat64Array;
    /** Check for generator function. @since 0.0.0-alpha.2 */
    isGeneratorFunction: typeof isGeneratorFunction;
    /** Check for generator object. @since 0.0.0-alpha.2 */
    isGeneratorObject: typeof isGeneratorObject;
    /** Check for Int8Array. @since 0.0.0-alpha.2 */
    isInt8Array: typeof isInt8Array;
    /** Check for Int16Array. @since 0.0.0-alpha.2 */
    isInt16Array: typeof isInt16Array;
    /** Check for Int32Array. @since 0.0.0-alpha.2 */
    isInt32Array: typeof isInt32Array;
    /** Check for Map. @since 0.0.0-alpha.2 */
    isMap: typeof isMap;
    /** Check for Map iterator. @since 0.0.0-alpha.2 */
    isMapIterator: typeof isMapIterator;
    /** Check for ES module namespace object. @since 0.0.0-alpha.2 */
    isModuleNamespaceObject: typeof isModuleNamespaceObject;
    /** Check for native Error. @since 0.0.0-alpha.2 */
    isNativeError: typeof isNativeError;
    /** Check for boxed Number object. @since 0.0.0-alpha.2 */
    isNumberObject: typeof isNumberObject;
    /** Check for native Promise. @since 0.0.0-alpha.2 */
    isPromise: typeof isPromise;
    /** Check for Proxy. @since 0.0.0-alpha.2 */
    isProxy: typeof isProxy;
    /** Check for RegExp. @since 0.0.0-alpha.2 */
    isRegExp: typeof isRegExp;
    /** Check for Set. @since 0.0.0-alpha.2 */
    isSet: typeof isSet;
    /** Check for Set iterator. @since 0.0.0-alpha.2 */
    isSetIterator: typeof isSetIterator;
    /** Check for SharedArrayBuffer. @since 0.0.0-alpha.2 */
    isSharedArrayBuffer: typeof isSharedArrayBuffer;
    /** Check for boxed String object. @since 0.0.0-alpha.2 */
    isStringObject: typeof isStringObject;
    /** Check for boxed Symbol object. @since 0.0.0-alpha.2 */
    isSymbolObject: typeof isSymbolObject;
    /** Check for TypedArray. @since 0.0.0-alpha.2 */
    isTypedArray: typeof isTypedArray;
    /** Check for Uint8Array. @since 0.0.0-alpha.2 */
    isUint8Array: typeof isUint8Array;
    /** Check for Uint8ClampedArray. @since 0.0.0-alpha.2 */
    isUint8ClampedArray: typeof isUint8ClampedArray;
    /** Check for Uint16Array. @since 0.0.0-alpha.2 */
    isUint16Array: typeof isUint16Array;
    /** Check for Uint32Array. @since 0.0.0-alpha.2 */
    isUint32Array: typeof isUint32Array;
    /** Check for WeakMap. @since 0.0.0-alpha.2 */
    isWeakMap: typeof isWeakMap;
    /** Check for WeakSet. @since 0.0.0-alpha.2 */
    isWeakSet: typeof isWeakSet;
    /** Check for boxed BigInt object. @since Unreleased */
    isBigIntObject: typeof isBigIntObject;
    /** Check for CryptoKey. @since Unreleased */
    isCryptoKey: typeof isCryptoKey;
    /** Check for external object. @since Unreleased */
    isExternal: typeof isExternal;
    /** Check for Float16Array. @since Unreleased */
    isFloat16Array: typeof isFloat16Array;
    /** Check for KeyObject. @since Unreleased */
    isKeyObject: typeof isKeyObject;
  };
  /**
   * Default export object providing all `node:util/types` predicates.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
