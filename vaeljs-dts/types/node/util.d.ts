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
     * Convert a Node-style callback function taking no extra arguments into one returning a `Promise`.
     *
     * @param fn Callback-style function `(callback) => void`.
     * @returns Function returning `Promise<TResult>`.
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
    /** Return `true` if `value` is an `ArrayBuffer` or `SharedArrayBuffer`. @since 0.0.0-alpha.2 */
    isAnyArrayBuffer(value: unknown): value is ArrayBufferLike;
    /** Return `true` if `value` is an `arguments` object. @since 0.0.0-alpha.2 */
    isArgumentsObject(value: unknown): boolean;
    /** Return `true` if `value` is an `ArrayBuffer`. @since 0.0.0-alpha.2 */
    isArrayBuffer(value: unknown): value is ArrayBuffer;
    /** Return `true` if `value` is an `ArrayBufferView` (`TypedArray` or `DataView`). @since 0.0.0-alpha.2 */
    isArrayBufferView(value: unknown): value is ArrayBufferView;
    /** Return `true` if `value` is an `async` function. @since 0.0.0-alpha.2 */
    isAsyncFunction(value: unknown): boolean;
    /** Return `true` if `value` is a `BigInt64Array`. @since 0.0.0-alpha.2 */
    isBigInt64Array(value: unknown): value is BigInt64Array;
    /** Return `true` if `value` is a `BigUint64Array`. @since 0.0.0-alpha.2 */
    isBigUint64Array(value: unknown): value is BigUint64Array;
    /** Return `true` if `value` is a boxed `Boolean` object. @since 0.0.0-alpha.2 */
    isBooleanObject(value: unknown): boolean;
    /** Return `true` if `value` is a boxed primitive object (`Boolean`, `Number`, `String`, `Symbol`, `BigInt`). @since 0.0.0-alpha.2 */
    isBoxedPrimitive(value: unknown): boolean;
    /** Return `true` if `value` is a `DataView`. @since 0.0.0-alpha.2 */
    isDataView(value: unknown): value is DataView;
    /** Return `true` if `value` is a `Date`. @since 0.0.0-alpha.2 */
    isDate(value: unknown): value is Date;
    /** Return `true` if `value` is a `Float32Array`. @since 0.0.0-alpha.2 */
    isFloat32Array(value: unknown): value is Float32Array;
    /** Return `true` if `value` is a `Float64Array`. @since 0.0.0-alpha.2 */
    isFloat64Array(value: unknown): value is Float64Array;
    /** Return `true` if `value` is a generator function. @since 0.0.0-alpha.2 */
    isGeneratorFunction(value: unknown): boolean;
    /** Return `true` if `value` is a generator object. @since 0.0.0-alpha.2 */
    isGeneratorObject(value: unknown): boolean;
    /** Return `true` if `value` is an `Int8Array`. @since 0.0.0-alpha.2 */
    isInt8Array(value: unknown): value is Int8Array;
    /** Return `true` if `value` is an `Int16Array`. @since 0.0.0-alpha.2 */
    isInt16Array(value: unknown): value is Int16Array;
    /** Return `true` if `value` is an `Int32Array`. @since 0.0.0-alpha.2 */
    isInt32Array(value: unknown): value is Int32Array;
    /** Return `true` if `value` is a `Map`. @since 0.0.0-alpha.2 */
    isMap(value: unknown): value is Map<unknown, unknown>;
    /** Return `true` if `value` is a `Map` iterator. @since 0.0.0-alpha.2 */
    isMapIterator(value: unknown): boolean;
    /** Return `true` if `value` is an ES module namespace object. @since 0.0.0-alpha.2 */
    isModuleNamespaceObject(value: unknown): boolean;
    /** Return `true` if `value` is a native `Error` instance. @since 0.0.0-alpha.2 */
    isNativeError(value: unknown): value is Error;
    /** Return `true` if `value` is a boxed `Number` object. @since 0.0.0-alpha.2 */
    isNumberObject(value: unknown): boolean;
    /** Return `true` if `value` is a native `Promise`. @since 0.0.0-alpha.2 */
    isPromise(value: unknown): value is Promise<unknown>;
    /** Return `true` if `value` is a `Proxy`. @since 0.0.0-alpha.2 */
    isProxy(value: unknown): boolean;
    /** Return `true` if `value` is a `RegExp`. @since 0.0.0-alpha.2 */
    isRegExp(value: unknown): value is RegExp;
    /** Return `true` if `value` is a `Set`. @since 0.0.0-alpha.2 */
    isSet(value: unknown): value is Set<unknown>;
    /** Return `true` if `value` is a `Set` iterator. @since 0.0.0-alpha.2 */
    isSetIterator(value: unknown): boolean;
    /** Return `true` if `value` is a `SharedArrayBuffer`. @since 0.0.0-alpha.2 */
    isSharedArrayBuffer(value: unknown): value is SharedArrayBuffer;
    /** Return `true` if `value` is a boxed `String` object. @since 0.0.0-alpha.2 */
    isStringObject(value: unknown): boolean;
    /** Return `true` if `value` is a boxed `Symbol` object. @since 0.0.0-alpha.2 */
    isSymbolObject(value: unknown): boolean;
    /** Return `true` if `value` is a `TypedArray`. @since 0.0.0-alpha.2 */
    isTypedArray(value: unknown): value is ArrayBufferView;
    /** Return `true` if `value` is a `Uint8Array`. @since 0.0.0-alpha.2 */
    isUint8Array(value: unknown): value is Uint8Array;
    /** Return `true` if `value` is a `Uint8ClampedArray`. @since 0.0.0-alpha.2 */
    isUint8ClampedArray(value: unknown): value is Uint8ClampedArray;
    /** Return `true` if `value` is a `Uint16Array`. @since 0.0.0-alpha.2 */
    isUint16Array(value: unknown): value is Uint16Array;
    /** Return `true` if `value` is a `Uint32Array`. @since 0.0.0-alpha.2 */
    isUint32Array(value: unknown): value is Uint32Array;
    /** Return `true` if `value` is a `WeakMap`. @since 0.0.0-alpha.2 */
    isWeakMap(value: unknown): value is WeakMap<object, unknown>;
    /** Return `true` if `value` is a `WeakSet`. @since 0.0.0-alpha.2 */
    isWeakSet(value: unknown): value is WeakSet<object>;
  }

  /**
   * Format a string using `printf`-style placeholders (`%s`, `%d`, `%i`, `%f`, `%j`, `%o`, `%O`, `%c`, `%%`).
   *
   * @param format Format template or first value to format.
   * @param param Additional values interpolated or appended to the output.
   * @returns Formatted string.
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
   * @since 0.0.0-alpha.2
   */
  export function inherits(constructor: unknown, superConstructor: unknown): void;

  /**
   * Parse command-line option flags and positional arguments.
   *
   * @param config Optional argument vector, option schema, and parser flags.
   * @returns Parsed `values`, `positionals`, and optional `tokens`.
   * @throws {TypeError} on invalid configuration or unknown/malformed arguments in strict mode.
   * @since 0.0.0-alpha.2
   */
  export function parseArgs(config?: ParseArgsConfig): ParsedArgs;

  /**
   * Apply ANSI/VT formatting `format` to `text`.
   *
   * @param format Style name or array of style names.
   * @param text Input text to style.
   * @param options Optional stream validation settings.
   * @returns Styled string (or `text` unchanged when color is disabled).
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
     * @since 0.0.0-alpha.2
     */
    encode(input?: string): Uint8Array;
    /**
     * Encode `source` into the existing `destination` `Uint8Array`.
     *
     * @param source Input string to encode.
     * @param destination Destination buffer receiving UTF-8 bytes.
     * @returns Object reporting UTF-16 code units `read` and UTF-8 bytes `written`.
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
   * @since 0.0.0-alpha.2
   */
  export function isDeepStrictEqual(val1: unknown, val2: unknown): boolean;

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
