/**
 * Node-compatible formatting, inspection, promisification, CLI argument parsing,
 * VT/ANSI helpers, and UTF-8 text encoding utilities.
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { format, inspect, isDeepStrictEqual, parseArgs } from "node:util";
 *
 * console.log(format("%s=%d", "count", 3));
 * console.log(inspect({ ok: true }, { depth: 2 }));
 * console.log(isDeepStrictEqual({ a: 1 }, { a: 1 }));
 * const parsed = parseArgs({ args: ["--flag", "pos"], options: { flag: { type: "boolean" } } });
 * console.log(parsed.values.flag, parsed.positionals);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:util" {
  /**
   * Options controlling `inspect()` and `formatWithOptions()` output.
   *
   * @since 0.0.0-alpha.2
   */
  export interface InspectOptions {
    /** Include non-enumerable properties and symbols when `true`. @since 0.0.0-alpha.2 */
    showHidden?: boolean;
    /** Maximum object recursion depth (`null` for unlimited). @since 0.0.0-alpha.2 */
    depth?: number | null;
    /** Enable ANSI color codes in formatted output. @since 0.0.0-alpha.2 */
    colors?: boolean;
    /** Invoke custom `[inspect.custom]` hooks when `true` (default `true`). @since 0.0.0-alpha.2 */
    customInspect?: boolean;
    /** Show `Proxy` target and handler details when `true`. @since 0.0.0-alpha.2 */
    showProxy?: boolean;
    /** Maximum number of array/typed-array/collection elements to display (`null` for unlimited). @since 0.0.0-alpha.2 */
    maxArrayLength?: number | null;
    /** Maximum string length before truncation (`null` for unlimited). @since 0.0.0-alpha.2 */
    maxStringLength?: number | null;
    /** Column width where multi-line formatting breaks. @since 0.0.0-alpha.2 */
    breakLength?: number;
    /** Compact formatting threshold (`boolean` or max single-line fields). @since 0.0.0-alpha.2 */
    compact?: boolean | number;
    /** Sort object keys lexicographically when `true`. @since 0.0.0-alpha.2 */
    sorted?: boolean | ((a: string, b: string) => number);
    /** Include `get`/`set` indicator for accessor properties when `true`. @since 0.0.0-alpha.2 */
    getters?: boolean | "get" | "set";
    /** Insert numeric separators in bigints and numbers when `true`. @since 0.0.0-alpha.2 */
    numericSeparator?: boolean;
  }

  /**
   * Callable `inspect` helper interface exposing `inspect.custom`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface InspectFunction {
    /**
     * Format `object` into a human-readable diagnostic string.
     *
     * @param object Value to inspect.
     * @param showHidden Include non-enumerable properties when `true`.
     * @param depth Maximum recursion depth (`null` for unlimited).
     * @param color Enable ANSI colors when `true`.
     * @returns Formatted representation of `object`.
     * @example
     * ```ts
     * import { inspect } from "node:util";
     *
     * console.log(inspect({ a: { b: [1, 2] } }, false, 2, false));
     * ```
     * @example
     * ```ts
     * import { inspect } from "node:util";
     *
     * console.log(inspect({ user: "dev", roles: ["admin"] }, { depth: null, compact: true }));
     * ```
     * @since 0.0.0-alpha.2
     */
    (object: unknown, showHidden?: boolean, depth?: number | null, color?: boolean): string;
    /**
     * Format `object` into a human-readable diagnostic string using `options`.
     *
     * @param object Value to inspect.
     * @param options Formatting options object.
     * @returns Formatted representation of `object`.
     * @since 0.0.0-alpha.2
     */
    (object: unknown, options?: InspectOptions): string;
    /**
     * Symbol key allowing objects to define custom `inspect()` formatting.
     *
     * @since 0.0.0-alpha.2
     */
    readonly custom: symbol;
  }

  /**
   * Callable `promisify` helper interface exposing `promisify.custom`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PromisifyFunction {
    /**
     * Promisify a descriptor read, preserving both the count and the destination view.
     * @example
     * ```ts
     * import { close, openSync, read } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r");
     * try { console.log((await promisify(read)(fd)).bytesRead); } finally { close(fd); }
     * ```
     */
    (fn: typeof import("node:fs").read): import("node:fs").PromisifiedRead;
    /**
     * Promisify a descriptor write, preserving both the count and the original input.
     * @example
     * ```ts
     * import { close, openSync, write } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r+");
     * try { console.log((await promisify(write)(fd, "A")).bytesWritten); } finally { close(fd); }
     * ```
     */
    (fn: typeof import("node:fs").write): import("node:fs").PromisifiedWrite;
    /**
     * Convert a Node-style callback function taking no extra arguments into one returning a `Promise`.
     *
     * @param fn Callback-style function `(callback) => void`.
     * @returns Function returning `Promise<TResult>`.
     * @example
     * ```ts
     * import { promisify } from "node:util";
     *
     * function getPort(cb: (err: unknown, port: number) => void): void {
     *   cb(null, 8080);
     * }
     * const getPortAsync = promisify(getPort);
     * console.log(await getPortAsync()); // 8080
     * ```
     * @example
     * ```ts
     * import { promisify } from "node:util";
     *
     * function addCb(a: number, b: number, cb: (err: unknown, sum: number) => void): void {
     *   cb(null, a + b);
     * }
     * const addAsync = promisify(addCb);
     * console.log(await addAsync(2, 3)); // 5
     * ```
     * @since 0.0.0-alpha.2
     */
    <TResult>(fn: (callback: (err: unknown, result: TResult) => void) => void): () => Promise<TResult>;
    /**
     * Convert a Node-style callback function taking `(arg1, ..., callback)` into one returning a `Promise`.
     *
     * @param fn Callback-style function.
     * @returns Function returning `Promise<TResult>`.
     * @since 0.0.0-alpha.2
     */
    <TArgs extends any[], TResult>(
      fn: (...args: [...TArgs, (err: unknown, result: TResult) => void]) => void,
    ): (...args: TArgs) => Promise<TResult>;
    /**
     * Convert a custom or variadic callback function into one returning a `Promise`.
     *
     * @param fn Function to wrap.
     * @returns Promisified wrapper function.
     * @since 0.0.0-alpha.2
     */
    (fn: (...args: any[]) => any): (...args: any[]) => Promise<any>;
    /**
     * Symbol key allowing functions to provide a custom `promisify()` implementation.
     *
     * @since 0.0.0-alpha.2
     */
    readonly custom: symbol;
  }

  /**
   * Single option specification accepted by `parseArgs({ options })`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ParseArgsOptionConfig {
    /** Expected value type (`"string"` or `"boolean"`). @since 0.0.0-alpha.2 */
    type: "string" | "boolean";
    /** Allow passing the option multiple times, returning an array of values. @since 0.0.0-alpha.2 */
    multiple?: boolean;
    /** Optional single-character short alias (for example `"v"` for `-v`). @since 0.0.0-alpha.2 */
    short?: string;
    /** Default value when the option is not supplied. @since 0.0.0-alpha.2 */
    default?: string | boolean | string[] | boolean[];
  }

  /**
   * Configuration object accepted by `parseArgs(config)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ParseArgsConfig {
    /** Argument vector to parse (defaults to `process.argv.slice(2)`). @since 0.0.0-alpha.2 */
    args?: readonly string[];
    /** Named option definitions keyed by long option name. @since 0.0.0-alpha.2 */
    options?: Record<string, ParseArgsOptionConfig>;
    /** Throw on unknown options or unexpected positional arguments (default `true`). @since 0.0.0-alpha.2 */
    strict?: boolean;
    /** Allow positional arguments (defaults to `!strict` or `true` when `allowPositionals` is set). @since 0.0.0-alpha.2 */
    allowPositionals?: boolean;
    /** Allow `--no-<flag>` negations for boolean options. @since 0.0.0-alpha.2 */
    allowNegative?: boolean;
    /** Return raw ordered parse tokens alongside `values` and `positionals`. @since 0.0.0-alpha.2 */
    tokens?: boolean;
  }

  /**
   * Parsed token emitted when `parseArgs({ tokens: true })` is used.
   *
   * @since 0.0.0-alpha.2
   */
  export type ParseArgsToken =
    | {
        /** Token kind (`"option"`). @since 0.0.0-alpha.2 */
        kind: "option";
        /** Canonical long option name. @since 0.0.0-alpha.2 */
        name: string;
        /** Raw flag token as passed in `args`. @since 0.0.0-alpha.2 */
        rawName: string;
        /** Zero-based index in `args`. @since 0.0.0-alpha.2 */
        index: number;
        /** Parsed string value when `type === "string"`. @since 0.0.0-alpha.2 */
        value: string | undefined;
        /** Raw inline value indicator (`true` for `--foo=bar`). @since 0.0.0-alpha.2 */
        inlineValue: boolean | undefined;
      }
    | {
        /** Token kind (`"positional"`). @since 0.0.0-alpha.2 */
        kind: "positional";
        /** Positional argument string. @since 0.0.0-alpha.2 */
        value: string;
        /** Zero-based index in `args`. @since 0.0.0-alpha.2 */
        index: number;
      }
    | {
        /** Token kind (`"option-terminator"`). @since 0.0.0-alpha.2 */
        kind: "option-terminator";
        /** Zero-based index of `"--"` in `args`. @since 0.0.0-alpha.2 */
        index: number;
      };

  /**
   * Result returned by `parseArgs()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ParsedArgs {
    /** Map from option name to parsed value(s). @since 0.0.0-alpha.2 */
    values: Record<string, string | boolean | Array<string | boolean> | undefined>;
    /** Ordered array of positional argument strings. @since 0.0.0-alpha.2 */
    positionals: string[];
    /** Ordered parse tokens when `tokens: true` was requested. @since 0.0.0-alpha.2 */
    tokens?: ParseArgsToken[];
  }

  /**
   * Supported style names accepted by `styleText()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type StyleTextFormat =
    | "reset"
    | "bold"
    | "dim"
    | "italic"
    | "underline"
    | "blink"
    | "inverse"
    | "hidden"
    | "strikethrough"
    | "doubleunderline"
    | "black"
    | "red"
    | "green"
    | "yellow"
    | "blue"
    | "magenta"
    | "cyan"
    | "white"
    | "gray"
    | "grey"
    | "blackBright"
    | "redBright"
    | "greenBright"
    | "yellowBright"
    | "blueBright"
    | "magentaBright"
    | "cyanBright"
    | "whiteBright"
    | "bgBlack"
    | "bgRed"
    | "bgGreen"
    | "bgYellow"
    | "bgBlue"
    | "bgMagenta"
    | "bgCyan"
    | "bgWhite"
    | "bgGray"
    | "bgGrey"
    | "bgBlackBright"
    | "bgRedBright"
    | "bgGreenBright"
    | "bgYellowBright"
    | "bgBlueBright"
    | "bgMagentaBright"
    | "bgCyanBright"
    | "bgWhiteBright"
    | (string & {});

  /**
   * Options accepted by `styleText()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface StyleTextOptions {
    /** Validate whether the target stream supports color output. @since 0.0.0-alpha.2 */
    validateStream?: boolean;
    /** Target output stream checked when `validateStream` is `true`. @since 0.0.0-alpha.2 */
    stream?: unknown;
  }

  /**
   * Options accepted by `new TextDecoder(label, options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TextDecoderOptions {
    /** Throw a `TypeError` on invalid byte sequences instead of emitting `U+FFFD`. @since 0.0.0-alpha.2 */
    fatal?: boolean;
    /** Preserve a leading UTF-8/UTF-16 BOM instead of stripping it. @since 0.0.0-alpha.2 */
    ignoreBOM?: boolean;
  }

  /**
   * Options accepted by `TextDecoder.prototype.decode(input, options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TextDecodeOptions {
    /** Defer incomplete multi-byte trailing sequences to the next `decode()` call. @since 0.0.0-alpha.2 */
    stream?: boolean;
  }

  /**
   * Runtime type-checking predicates exposed on `util.types` (`node:util/types`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface UtilTypes {
    /**
     * Return `true` if `value` is an `ArrayBuffer` or `SharedArrayBuffer`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isAnyArrayBuffer(new ArrayBuffer(8))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isAnyArrayBuffer(value: unknown): value is ArrayBufferLike;
    /**
     * Return `true` if `value` is an `arguments` object.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * function check(..._args: unknown[]) {
     *   console.log(types.isArgumentsObject(arguments)); // true
     * }
     * check(1, 2);
     * ```
     * @since 0.0.0-alpha.2
     */
    isArgumentsObject(value: unknown): boolean;
    /**
     * Return `true` if `value` is an `ArrayBuffer`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isArrayBuffer(new ArrayBuffer(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isArrayBuffer(value: unknown): value is ArrayBuffer;
    /**
     * Return `true` if `value` is an `ArrayBufferView` (`TypedArray` or `DataView`).
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isArrayBufferView(new Uint8Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isArrayBufferView(value: unknown): value is ArrayBufferView;
    /**
     * Return `true` if `value` is an `async` function.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isAsyncFunction(async () => {})); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isAsyncFunction(value: unknown): boolean;
    /**
     * Return `true` if `value` is a `BigInt64Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isBigInt64Array(new BigInt64Array(2))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isBigInt64Array(value: unknown): value is BigInt64Array;
    /**
     * Return `true` if `value` is a `BigUint64Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isBigUint64Array(new BigUint64Array(2))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isBigUint64Array(value: unknown): value is BigUint64Array;
    /**
     * Return `true` if `value` is a boxed `Boolean` object.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isBooleanObject(new Boolean(true))); // true
     * console.log(types.isBooleanObject(true)); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    isBooleanObject(value: unknown): boolean;
    /**
     * Return `true` if `value` is a boxed primitive object (`Boolean`, `Number`, `String`, `Symbol`, `BigInt`).
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isBoxedPrimitive(new Number(42))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isBoxedPrimitive(value: unknown): boolean;
    /**
     * Return `true` if `value` is a `DataView`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isDataView(new DataView(new ArrayBuffer(8)))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isDataView(value: unknown): value is DataView;
    /**
     * Return `true` if `value` is a `Date`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isDate(new Date())); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isDate(value: unknown): value is Date;
    /**
     * Return `true` if `value` is a `Float32Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isFloat32Array(new Float32Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isFloat32Array(value: unknown): value is Float32Array;
    /**
     * Return `true` if `value` is a `Float64Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isFloat64Array(new Float64Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isFloat64Array(value: unknown): value is Float64Array;
    /**
     * Return `true` if `value` is a generator function.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * function* gen() { yield 1; }
     * console.log(types.isGeneratorFunction(gen)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isGeneratorFunction(value: unknown): boolean;
    /**
     * Return `true` if `value` is a generator object.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * function* gen() { yield 1; }
     * console.log(types.isGeneratorObject(gen())); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isGeneratorObject(value: unknown): boolean;
    /**
     * Return `true` if `value` is an `Int8Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isInt8Array(new Int8Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isInt8Array(value: unknown): value is Int8Array;
    /**
     * Return `true` if `value` is an `Int16Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isInt16Array(new Int16Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isInt16Array(value: unknown): value is Int16Array;
    /**
     * Return `true` if `value` is an `Int32Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isInt32Array(new Int32Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isInt32Array(value: unknown): value is Int32Array;
    /**
     * Return `true` if `value` is a `Map`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isMap(new Map())); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isMap(value: unknown): value is Map<unknown, unknown>;
    /**
     * Return `true` if `value` is a `Map` iterator.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isMapIterator(new Map().entries())); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isMapIterator(value: unknown): boolean;
    /**
     * Return `true` if `value` is an ES module namespace object.
     *
     * @example
     * ```ts
     * import * as utilNs from "node:util";
     *
     * console.log(utilNs.types.isModuleNamespaceObject(utilNs)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isModuleNamespaceObject(value: unknown): boolean;
    /**
     * Return `true` if `value` is a native `Error` instance.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isNativeError(new TypeError("bad"))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isNativeError(value: unknown): value is Error;
    /**
     * Return `true` if `value` is a boxed `Number` object.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isNumberObject(new Number(1))); // true
     * console.log(types.isNumberObject(1)); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    isNumberObject(value: unknown): boolean;
    /**
     * Return `true` if `value` is a native `Promise`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isPromise(Promise.resolve(1))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isPromise(value: unknown): value is Promise<unknown>;
    /**
     * Return `true` if `value` is a `Proxy`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isProxy(new Proxy({}, {}))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isProxy(value: unknown): boolean;
    /**
     * Return `true` if `value` is a `RegExp`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isRegExp(/abc/)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isRegExp(value: unknown): value is RegExp;
    /**
     * Return `true` if `value` is a `Set`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isSet(new Set([1, 2]))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isSet(value: unknown): value is Set<unknown>;
    /**
     * Return `true` if `value` is a `Set` iterator.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isSetIterator(new Set().values())); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isSetIterator(value: unknown): boolean;
    /**
     * Return `true` if `value` is a `SharedArrayBuffer`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isSharedArrayBuffer(new SharedArrayBuffer(8))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isSharedArrayBuffer(value: unknown): value is SharedArrayBuffer;
    /**
     * Return `true` if `value` is a boxed `String` object.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isStringObject(new String("hi"))); // true
     * console.log(types.isStringObject("hi")); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    isStringObject(value: unknown): boolean;
    /**
     * Return `true` if `value` is a boxed `Symbol` object.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isSymbolObject(Object(Symbol("id")))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isSymbolObject(value: unknown): boolean;
    /**
     * Return `true` if `value` is a `TypedArray`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isTypedArray(new Int16Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isTypedArray(value: unknown): value is ArrayBufferView;
    /**
     * Return `true` if `value` is a `Uint8Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isUint8Array(new Uint8Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isUint8Array(value: unknown): value is Uint8Array;
    /**
     * Return `true` if `value` is a `Uint8ClampedArray`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isUint8ClampedArray(new Uint8ClampedArray(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isUint8ClampedArray(value: unknown): value is Uint8ClampedArray;
    /**
     * Return `true` if `value` is a `Uint16Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isUint16Array(new Uint16Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isUint16Array(value: unknown): value is Uint16Array;
    /**
     * Return `true` if `value` is a `Uint32Array`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isUint32Array(new Uint32Array(4))); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isUint32Array(value: unknown): value is Uint32Array;
    /**
     * Return `true` if `value` is a `WeakMap`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isWeakMap(new WeakMap())); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isWeakMap(value: unknown): value is WeakMap<object, unknown>;
    /**
     * Return `true` if `value` is a `WeakSet`.
     *
     * @example
     * ```ts
     * import { types } from "node:util";
     *
     * console.log(types.isWeakSet(new WeakSet())); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    isWeakSet(value: unknown): value is WeakSet<object>;
  }

  /**
   * Format a string using `printf`-style placeholders (`%s`, `%d`, `%i`, `%f`, `%j`, `%o`, `%O`, `%c`, `%%`).
   *
   * @param format Format template or first value to format.
   * @param param Additional values interpolated or appended to the output.
   * @returns Formatted string.
   * @example
   * ```ts
   * import { format } from "node:util";
   *
   * console.log(format("%s:%d", "port", 8080)); // "port:8080"
   * ```
   * @example
   * ```ts
   * import { format } from "node:util";
   *
   * console.log(format("items:", { count: 2 }, [1, 2]));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function format(format?: unknown, ...param: unknown[]): string;

  /**
   * Format a string using `printf`-style placeholders and `inspectOptions`.
   *
   * @param inspectOptions Inspection options applied to `%o`, `%O`, and trailing object arguments.
   * @param format Format template or first value to format.
   * @param param Additional values interpolated or appended to the output.
   * @returns Formatted string.
   * @example
   * ```ts
   * import { formatWithOptions } from "node:util";
   *
   * console.log(formatWithOptions({ colors: false, depth: 3 }, "data: %O", { nested: { ok: true } }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function formatWithOptions(
    inspectOptions: InspectOptions,
    format?: unknown,
    ...param: unknown[]
  ): string;

  /**
   * Format any JavaScript value into a human-readable diagnostic string.
   *
   * @since 0.0.0-alpha.2
   */
  export const inspect: InspectFunction;

  /**
   * Convert an error-first callback function into a `Promise`-returning function.
   *
   * @since 0.0.0-alpha.2
   */
  export const promisify: PromisifyFunction;

  /**
   * Wrap an `async` (or `Promise`-returning) function to accept an error-first callback.
   *
   * @param fn Async function to wrap.
   * @returns Callback-style wrapper function.
   * @throws {TypeError} when `fn` is not a function.
   * @example
   * ```ts
   * import { callbackify } from "node:util";
   *
   * const fn = callbackify(async (n: number) => n * 2);
   * fn(21, (err, res) => {
   *   if (!err) console.log(res); // 42
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function callbackify<TArgs extends any[], TResult>(
    fn: (...args: TArgs) => Promise<TResult>,
  ): (...args: [...TArgs, (err: unknown, result: TResult) => void]) => void;

  /**
   * Wrap `fn` to mark it deprecated and emit a deprecation warning once with `msg`.
   *
   * @param fn Function to wrap.
   * @param msg Deprecation warning message.
   * @param code Optional deprecation code (for example `"DEP0001"`).
   * @returns Wrapped function forwarding all arguments and `this`.
   * @example
   * ```ts
   * import { deprecate } from "node:util";
   *
   * const oldApi = deprecate((x: number) => x + 1, "oldApi is deprecated", "DEP0001");
   * console.log(oldApi(41)); // 42
   * ```
   * @since 0.0.0-alpha.2
   */
  export function deprecate<T extends (...args: any[]) => any>(
    fn: T,
    msg: string,
    code?: string,
  ): T;

  /**
   * Inherit prototype methods from `superConstructor` onto `constructor`.
   *
   * @param constructor Subclass constructor function.
   * @param superConstructor Superclass constructor function.
   * @throws {TypeError} when either argument is invalid.
   * @example
   * ```ts
   * import { EventEmitter } from "node:events";
   * import { inherits } from "node:util";
   *
   * function MyBus(this: EventEmitter) {
   *   EventEmitter.call(this);
   * }
   * inherits(MyBus, EventEmitter);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function inherits(constructor: unknown, superConstructor: unknown): void;

  /**
   * Parse command-line option flags and positional arguments.
   *
   * @param config Optional argument vector, option schema, and parser flags.
   * @returns Parsed `values`, `positionals`, and optional `tokens`.
   * @throws {TypeError} on invalid configuration or unknown/malformed arguments in strict mode.
   * @example
   * ```ts
   * import { parseArgs } from "node:util";
   *
   * const { values, positionals } = parseArgs({
   *   args: ["-v", "--port", "3000", "serve"],
   *   options: { verbose: { type: "boolean", short: "v" }, port: { type: "string" } },
   *   allowPositionals: true,
   * });
   * console.log(values.verbose, values.port, positionals);
   * ```
   * @example
   * ```ts
   * import { parseArgs } from "node:util";
   *
   * const { tokens } = parseArgs({ args: ["--flag", "file.ts"], options: { flag: { type: "boolean" } }, allowPositionals: true, tokens: true });
   * console.log(tokens?.length);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function parseArgs(config?: ParseArgsConfig): ParsedArgs;

  /**
   * Parse `.env`-formatted key/value configuration text into a null-prototype object.
   *
   * @param content Raw `.env` file contents.
   * @returns Null-prototype dictionary mapping parsed environment variable names to strings.
   * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `content` is not a string.
   * @example
   * ```ts
   * import { parseEnv } from "node:util";
   *
   * const parsed = parseEnv("PORT=3000\nHOST=localhost\n");
   * console.log(parsed.PORT);
   * ```
   * @since 0.0.0-alpha.14
   */
  export function parseEnv(content: string): Record<string, string | undefined>;

  /**
   * Apply ANSI/VT formatting `format` to `text`.
   *
   * @param format Style name or array of style names.
   * @param text Input text to style.
   * @param options Optional stream validation settings.
   * @returns Styled string (or `text` unchanged when color is disabled).
   * @example
   * ```ts
   * import { styleText } from "node:util";
   *
   * console.log(styleText("green", "ok"));
   * ```
   * @example
   * ```ts
   * import { styleText } from "node:util";
   *
   * console.log(styleText(["bold", "red"], "failed", { validateStream: false }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function styleText(
    format: StyleTextFormat | readonly StyleTextFormat[],
    text: string,
    options?: StyleTextOptions,
  ): string;

  /**
   * Remove VT / ANSI escape sequences from `str`.
   *
   * @param str String potentially containing ANSI/VT control sequences.
   * @returns Plain string with control sequences stripped.
   * @throws {TypeError} when `str` is not a string.
   * @example
   * ```ts
   * import { stripVTControlCharacters } from "node:util";
   *
   * console.log(stripVTControlCharacters("\x1b[31merror\x1b[0m")); // "error"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function stripVTControlCharacters(str: string): string;

  /**
   * WHATWG UTF-8 `TextEncoder` implementation.
   *
   * @since 0.0.0-alpha.2
   */
  export class TextEncoder {
    /**
     * Always `"utf-8"`.
     *
     * @since 0.0.0-alpha.2
     */
    readonly encoding: "utf-8";
    /**
     * Encode `input` as a UTF-8 `Uint8Array`.
     *
     * @param input Input string (default `""`).
     * @returns Newly allocated UTF-8 byte array.
     * @example
     * ```ts
     * import { TextEncoder } from "node:util";
     *
     * const encoder = new TextEncoder();
     * console.log(encoder.encode("hi")); // Uint8Array(2) [ 104, 105 ]
     * ```
     * @since 0.0.0-alpha.2
     */
    encode(input?: string): Uint8Array;
    /**
     * Encode `source` into the existing `destination` `Uint8Array`.
     *
     * @param source Input string to encode.
     * @param destination Destination buffer receiving UTF-8 bytes.
     * @returns Object reporting UTF-16 code units `read` and UTF-8 bytes `written`.
     * @example
     * ```ts
     * import { TextEncoder } from "node:util";
     *
     * const encoder = new TextEncoder();
     * const out = new Uint8Array(8);
     * console.log(encoder.encodeInto("abc", out)); // { read: 3, written: 3 }
     * ```
     * @since 0.0.0-alpha.2
     */
    encodeInto(source: string, destination: Uint8Array): { read: number; written: number };
  }

  /**
   * WHATWG `TextDecoder` implementation.
   *
   * @since 0.0.0-alpha.2
   */
  export class TextDecoder {
    /**
     * Normalized encoding label (for example `"utf-8"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly encoding: string;
    /**
     * Whether invalid byte sequences throw `TypeError`.
     *
     * @since 0.0.0-alpha.2
     */
    readonly fatal: boolean;
    /**
     * Whether a leading byte order mark (BOM) is preserved.
     *
     * @since 0.0.0-alpha.2
     */
    readonly ignoreBOM: boolean;
    /**
     * Construct a `TextDecoder` for `label` (default `"utf-8"`).
     *
     * @param label Encoding label.
     * @param options Decoder options (`fatal`, `ignoreBOM`).
     * @throws {RangeError} when `label` is unsupported.
     * @example
     * ```ts
     * import { TextDecoder } from "node:util";
     *
     * const decoder = new TextDecoder("utf-8", { fatal: true });
     * console.log(decoder.encoding, decoder.fatal); // "utf-8", true
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(label?: string, options?: TextDecoderOptions);
    /**
     * Decode `input` bytes into a JavaScript string.
     *
     * @param input Byte buffer or view to decode.
     * @param options Optional streaming flag.
     * @returns Decoded string.
     * @throws {TypeError} when `fatal` is `true` and input contains invalid byte sequences.
     * @example
     * ```ts
     * import { TextDecoder } from "node:util";
     *
     * const decoder = new TextDecoder();
     * console.log(decoder.decode(new Uint8Array([104, 105]))); // "hi"
     * ```
     * @since 0.0.0-alpha.2
     */
    decode(input?: ArrayBufferView | ArrayBuffer, options?: TextDecodeOptions): string;
  }

  /**
   * Return `true` if `val1` and `val2` are strictly deeply equal.
   *
   * @param val1 First value to compare.
   * @param val2 Second value to compare.
   * @returns `true` if deeply strictly equal, otherwise `false`.
   * @example
   * ```ts
   * import { isDeepStrictEqual } from "node:util";
   *
   * console.log(isDeepStrictEqual({ a: [1, 2] }, { a: [1, 2] })); // true
   * console.log(isDeepStrictEqual({ a: 1 }, { a: "1" })); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isDeepStrictEqual(val1: unknown, val2: unknown): boolean;

  /**
   * Minimal abort-signal contract accepted by {@link aborted}.
   *
   * @since 0.0.0-alpha.14
   */
  export interface UtilAbortSignalLike {
    readonly aborted: boolean;
    /**
     * Subscribe an abort listener to this signal.
     *
     * @example
     * ```ts
     * import type { UtilAbortSignalLike } from "node:util";
     *
     * function watch(sig: UtilAbortSignalLike) {
     *   sig.addEventListener("abort", () => {}, { once: true });
     * }
     * ```
     * @since 0.0.0-alpha.14
     */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /**
     * Remove a previously subscribed abort listener.
     *
     * @example
     * ```ts
     * import type { UtilAbortSignalLike } from "node:util";
     *
     * function unwatch(sig: UtilAbortSignalLike, fn: () => void) {
     *   sig.removeEventListener?.("abort", fn);
     * }
     * ```
     * @since 0.0.0-alpha.14
     */
    removeEventListener?(type: string, listener: (...args: any[]) => void): void;
  }

  /**
   * Return a promise that resolves when `signal` becomes aborted while
   * tracking `resource` weakly.
   *
   * Validates `signal` and `resource` before checking `signal.aborted`. When
   * `resource` is garbage-collected before `signal` aborts, the internal abort
   * listener is removed and the returned promise remains pending.
   *
   * @param signal Abort signal to observe.
   * @param resource Required object or function associated weakly with this subscription.
   * @returns Promise resolving once `signal` aborts while `resource` is still alive, or rejecting with `TypeError` (`ERR_INVALID_ARG_TYPE`).
   * @example
   * ```ts
   * import { aborted } from "node:util";
   *
   * const ac = new AbortController();
   * const resource = {};
   * const done = aborted(ac.signal, resource);
   * ac.abort();
   * await done;
   * ```
   * @since 0.0.0-alpha.14
   */
  export function aborted(signal: UtilAbortSignalLike, resource: object): Promise<void>;

  /**
   * Debug logger created by {@link debuglog}.
   *
   * @since 0.0.0-alpha.12
   */
  export interface DebugLogger {
    /**
     * Write a formatted debug line when this section is enabled.
     *
     * @param args Format string and substitution values, passed to `format`.
     * @throws {TypeError} when formatting the message fails.
     * @example
     * ```ts
     * import { debuglog } from "node:util";
     *
     * const log = debuglog("http");
     * log("request %s", "ok");
     * ```
     * @since 0.0.0-alpha.12
     */
    (...args: unknown[]): void;
    /**
     * Whether `NODE_DEBUG` enables this section.
     *
     * @since 0.0.0-alpha.12
     */
    enabled: boolean;
  }

  /**
   * Create a `NODE_DEBUG` logger for `section`.
   *
   * Available in both `vjs` and `vjs-lite`, including `wasm32`. `NODE_DEBUG`
   * is a comma- or whitespace-separated, case-insensitive list of section names
   * with `*` glob support. Enabled loggers write `<SECTION> <pid>: ` plus the
   * formatted message to stderr.
   *
   * @param section Debug section name such as `"http"` or `"net"`.
   * @param callback Optional function invoked once, on the first log call, with the logger.
   * @returns Logger function with an `enabled` property.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `section` is not a string.
   * @example
   * ```ts
   * import { debuglog } from "node:util";
   *
   * const log = debuglog("http");
   * console.log(log.enabled);
   * log("status %s", "ok");
   * ```
   * @since 0.0.0-alpha.12
   */
  export function debuglog(section: string, callback?: (logger: DebugLogger) => void): DebugLogger;

  /**
   * Alias of {@link debuglog}.
   *
   * Available in both `vjs` and `vjs-lite`, including `wasm32`.
   *
   * @param section Debug section name.
   * @param callback Optional function invoked once on the first log call.
   * @returns Logger function with an `enabled` property.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `section` is not a string.
   * @example
   * ```ts
   * import { debug } from "node:util";
   *
   * const log = debug("net");
   * console.log(typeof log, log.enabled);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function debug(section: string, callback?: (logger: DebugLogger) => void): DebugLogger;

  /**
   * Runtime type-checking predicates (`node:util/types`).
   *
   * @since 0.0.0-alpha.2
   */
  export const types: UtilTypes;

  /**
   * Default export mirroring `node:util` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Format a string using printf-style placeholders. @since 0.0.0-alpha.2 */
    format: typeof format;
    /** Format a string using printf-style placeholders and inspect options. @since 0.0.0-alpha.2 */
    formatWithOptions: typeof formatWithOptions;
    /** Format any JavaScript value into a diagnostic string. @since 0.0.0-alpha.2 */
    inspect: typeof inspect;
    /** Convert an error-first callback function to return a Promise. @since 0.0.0-alpha.2 */
    promisify: typeof promisify;
    /** Convert an async function to accept an error-first callback. @since 0.0.0-alpha.2 */
    callbackify: typeof callbackify;
    /** Wrap a function with a one-time deprecation warning. @since 0.0.0-alpha.2 */
    deprecate: typeof deprecate;
    /** Inherit prototype methods from one constructor to another. @since 0.0.0-alpha.2 */
    inherits: typeof inherits;
    /** Parse command-line arguments. @since 0.0.0-alpha.2 */
    parseArgs: typeof parseArgs;
    /** Parse `.env` text into key/value pairs. @since 0.0.0-alpha.14 */
    parseEnv: typeof parseEnv;
    /** Apply ANSI/VT formatting to text. @since 0.0.0-alpha.2 */
    styleText: typeof styleText;
    /** Strip VT/ANSI escape sequences from a string. @since 0.0.0-alpha.2 */
    stripVTControlCharacters: typeof stripVTControlCharacters;
    /** WHATWG UTF-8 TextEncoder class. @since 0.0.0-alpha.2 */
    TextEncoder: typeof TextEncoder;
    /** WHATWG TextDecoder class. @since 0.0.0-alpha.2 */
    TextDecoder: typeof TextDecoder;
    /** Deep strict equality check. @since 0.0.0-alpha.2 */
    isDeepStrictEqual: typeof isDeepStrictEqual;
    /** Resolve when an `AbortSignal` aborts. @since 0.0.0-alpha.14 */
    aborted: typeof aborted;
    /** Create a `NODE_DEBUG` logger. @since 0.0.0-alpha.12 */
    debuglog: typeof debuglog;
    /** Alias of `debuglog`. @since 0.0.0-alpha.12 */
    debug: typeof debug;
    /** Runtime type-checking predicates (`node:util/types`). @since 0.0.0-alpha.2 */
    readonly types: UtilTypes;
  };
  /**
   * Default export object providing all `node:util` helpers and classes.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
