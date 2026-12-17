/**
 * Mutable and read-only live views over arrays, typed arrays, and Unicode code-point slices.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Provides zero-copy `[start, end)` views over `Array` and typed arrays
 * (`Slice`, `ReadOnlySlice`) as well as Unicode code-point views over
 * `Uint32Array` (`CharSlice`, `ReadOnlyCharSlice`).
 *
 * @example
 * ```ts
 * import { CharSlice, slice } from "vael:slices";
 *
 * const nums = [10, 20, 30, 40];
 * const middle = slice(nums, 1, 3);
 * middle.set(0, 99);
 * console.log(nums); // [10, 99, 30, 40]
 *
 * const chars = CharSlice.fromString("hello");
 * chars.slice(0, 1).toUpper();
 * console.log(chars.toString()); // "Hello"
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:slices" {
  /**
   * Genuine typed array types accepted by `Slice` and `ReadOnlySlice` (excludes
   * `DataView` and proxies of typed arrays).
   *
   * @since 0.0.0-alpha.0
   */
  export type TypedArray =
    | Int8Array
    | Uint8Array
    | Uint8ClampedArray
    | Int16Array
    | Uint16Array
    | Int32Array
    | Uint32Array
    | Float32Array
    | Float64Array
    | Float16Array
    | BigInt64Array
    | BigUint64Array;

  /**
   * Valid live target for `Slice` and `ReadOnlySlice`.
   *
   * @since 0.0.0-alpha.0
   */
  export type SliceTarget<E = unknown> = E[] | readonly E[] | TypedArray;

  /**
   * Element type yielded by reading or iterating `Slice<T>` / `ReadOnlySlice<T>`.
   *
   * @since 0.0.0-alpha.0
   */
  export type SliceElement<T extends SliceTarget> =
    T extends readonly (infer E)[]
      ? E
      : T extends BigInt64Array | BigUint64Array
        ? bigint
        : number;

  /**
   * Snapshot type returned by `copy()`/`toArray()`: a new plain array for
   * array/readonly-array targets, or a new intrinsic base typed array. Typed
   * array subclasses are not preserved and `Symbol.species` is never consulted.
   *
   * @since 0.0.0-alpha.0
   */
  export type SliceCopy<T extends SliceTarget> =
    T extends readonly (infer E)[]
      ? E[]
      : T extends Int8Array
        ? Int8Array
        : T extends Uint8Array
          ? Uint8Array
          : T extends Uint8ClampedArray
            ? Uint8ClampedArray
            : T extends Int16Array
              ? Int16Array
              : T extends Uint16Array
                ? Uint16Array
                : T extends Int32Array
                  ? Int32Array
                  : T extends Uint32Array
                    ? Uint32Array
                    : T extends Float32Array
                      ? Float32Array
                      : T extends Float64Array
                        ? Float64Array
                        : T extends Float16Array
                          ? Float16Array
                          : T extends BigInt64Array
                            ? BigInt64Array
                            : T extends BigUint64Array
                              ? BigUint64Array
                              : TypedArray;

  /**
   * Mutable live view over a fixed `[start, end)` range of an `Array` or genuine
   * typed array.
   *
   * Construction, `slice`, `at`, `set`, `indexOf`, `includes`, and iteration do
   * not copy; `copy()`/`toArray()` are the explicit snapshot operations.
   *
   * Differences from `Array`/`%TypedArray%`: there are no index properties
   * (`view[0]` is `undefined`; use `at(index)`); `length` is a getter, not an
   * own data property; negative indices and out-of-range bounds throw
   * `RangeError` instead of clamping or counting from the end; `set(index,
   * value)` writes one element and returns `this` (not `%TypedArray%.prototype.set`);
   * holes read as `undefined` and `indexOf` does not skip them; views keep
   * fixed index bounds across target `splice`/`unshift`/length changes.
   *
   * @since 0.0.0-alpha.0
   */
  export class Slice<T extends SliceTarget = SliceTarget> {
    /**
     * Construct a mutable live view over `target[start..end)`.
     *
     * @param target Live `Array` or genuine typed array.
     * @param start Inclusive start index (integer `>= 0`, default `0`).
     * @param end Exclusive end index (integer `<= target.length`, default `target.length`).
     * @throws {TypeError} when `target` is invalid or a bound is not a number.
     * @throws {RangeError} when bounds are non-integer, negative, reversed, or out of range.
     * @example
     * ```ts
     * import { Slice } from "vael:slices";
     *
     * const items = [10, 20, 30, 40];
     * const view = new Slice(items, 1, 3);
     * console.log(view.at(0), view.length); // 20 2
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(target: T, start?: number, end?: number);

    /** Fixed number of elements in the view. @since 0.0.0-alpha.0 */
    readonly length: number;

    /** Whether `length === 0`. @since 0.0.0-alpha.0 */
    readonly isEmpty: boolean;

    /**
     * Read the element at view index `index`.
     *
     * @param index Zero-based view element index, `0 <= index < length`.
     * @returns Element at `index`.
     * @throws {TypeError} when `index` is not a number.
     * @throws {RangeError} when `index` is not an integer with `0 <= index < length`.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * const view = slice([10, 20, 30], 1);
     * console.log(view.at(0)); // 20
     * ```
     * @since 0.0.0-alpha.0
     */
    at(index: number): SliceElement<T>;

    /**
     * Write `value` through to the underlying target at view index `index`.
     *
     * @param index Zero-based view element index, `0 <= index < length`.
     * @param value New element value to write to the underlying target.
     * @returns `this` for chaining.
     * @throws {TypeError} when `index` is not a number or target rejects write.
     * @throws {RangeError} when `index` is not an integer with `0 <= index < length`.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * const arr = [1, 2, 3];
     * slice(arr, 1, 3).set(0, 99);
     * console.log(arr); // [1, 99, 3]
     * ```
     * @since 0.0.0-alpha.0
     */
    set(index: number, value: SliceElement<T>): this;

    /**
     * Return a nested mutable view over `[start, end)` relative to this view.
     *
     * @param start Inclusive start index relative to this view (default `0`).
     * @param end Exclusive end index relative to this view (default `this.length`).
     * @returns Nested mutable `Slice<T>`.
     * @throws {TypeError} when a bound is not a number.
     * @throws {RangeError} when bounds are invalid or out of range.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * const view = slice([10, 20, 30, 40], 1, 4);
     * const sub = view.slice(1, 2);
     * console.log(sub.at(0)); // 30
     * ```
     * @since 0.0.0-alpha.0
     */
    slice(start?: number, end?: number): Slice<T>;

    /**
     * Copy the current view range into a new `Array` or typed array of the same kind.
     *
     * @returns Fresh snapshot copy of this slice's elements.
     * Bulk snapshot and scan operations on an `Array` view refuse spans longer
     * than `1 << 24` elements with a `RangeError`; view creation and `at` stay
     * O(1). A typed-array target detached or shrunk below the fixed range also
     * throws `RangeError`.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * const snapshot = slice(new Uint8Array([1, 2, 3, 4]), 1, 3).copy();
     * console.log(snapshot); // Uint8Array(2) [ 2, 3 ]
     * ```
     * @since 0.0.0-alpha.0
     */
    copy(): SliceCopy<T>;

    /**
     * Alias of `copy()` matching the character-view snapshot method.
     *
     * @returns New snapshot array or intrinsic typed array.
     * @throws {RangeError} when the target no longer covers the fixed range, or
     * when an Array view exceeds the bounded bulk span.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * const view = slice([1, 2, 3]);
     * console.log(view.toArray()); // [1, 2, 3]
     * ```
     * @since 0.0.0-alpha.0
     */
    toArray(): SliceCopy<T>;

    /**
     * Return the first view index strictly equal (`===`) to `value`, or `-1`.
     * Array views longer than `1 << 24` elements throw `RangeError`.
     *
     * @param value Element value to search for.
     * @returns First matching index in `0 <= index < length`, or `-1`.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * const view = slice(["a", "b", "c", "b"], 1);
     * console.log(view.indexOf("b")); // 0
     * ```
     * @since 0.0.0-alpha.0
     */
    indexOf(value: SliceElement<T>): number;

    /**
     * Return `true` if any view element matches `value` under SameValueZero (`NaN` matches).
     * Array views longer than `1 << 24` elements throw `RangeError`.
     *
     * @param value Element value to search for.
     * @returns `true` if present in this view.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * const view = slice([1, Number.NaN, 3], 0, 2);
     * console.log(view.includes(Number.NaN)); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    includes(value: SliceElement<T>): boolean;

    /**
     * Iterate current elements in view order.
     *
     * @returns Iterator over elements in view order.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * for (const n of slice([10, 20, 30, 40], 1, 3)) {
     *   console.log(n);
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.iterator](): IterableIterator<SliceElement<T>>;
  }

  /**
   * Read-only live view over a fixed `[start, end)` range of an `Array` or
   * genuine typed array.
   *
   * Reads observe writes made through the target or another view.
   *
   * @since 0.0.0-alpha.0
   */
  export class ReadOnlySlice<T extends SliceTarget = SliceTarget> {
    /**
     * Construct a read-only live view over `target[start..end)`.
     *
     * @param target Live `Array` or genuine typed array.
     * @param start Inclusive start index (integer `>= 0`, default `0`).
     * @param end Exclusive end index (integer `<= target.length`, default `target.length`).
     * @throws {TypeError} when `target` is invalid or a bound is not a number.
     * @throws {RangeError} when bounds are non-integer, negative, reversed, or out of range.
     * @example
     * ```ts
     * import { ReadOnlySlice } from "vael:slices";
     *
     * const ro = new ReadOnlySlice([10, 20, 30], 0, 2);
     * console.log(ro.length, ro.at(1)); // 2 20
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(target: T, start?: number, end?: number);

    /** Fixed number of elements in the view. @since 0.0.0-alpha.0 */
    readonly length: number;

    /** Whether `length === 0`. @since 0.0.0-alpha.0 */
    readonly isEmpty: boolean;

    /**
     * Read the element at view index `index`.
     *
     * @param index Zero-based view element index, `0 <= index < length`.
     * @returns Element at `index`.
     * @throws {TypeError} when `index` is not a number.
     * @throws {RangeError} when `index` is out of range.
     * @example
     * ```ts
     * import { readonlySlice } from "vael:slices";
     *
     * const ro = readonlySlice([5, 6, 7], 1);
     * console.log(ro.at(0)); // 6
     * ```
     * @since 0.0.0-alpha.0
     */
    at(index: number): SliceElement<T>;

    /**
     * Return a nested read-only view over `[start, end)` relative to this view.
     *
     * @param start Inclusive start index relative to this view (default `0`).
     * @param end Exclusive end index relative to this view (default `this.length`).
     * @returns Nested `ReadOnlySlice<T>`.
     * @throws {TypeError} when a bound is not a number.
     * @throws {RangeError} when bounds are invalid or out of range.
     * @example
     * ```ts
     * import { readonlySlice } from "vael:slices";
     *
     * const ro = readonlySlice([1, 2, 3, 4]);
     * console.log(ro.slice(1, 3).copy()); // [2, 3]
     * ```
     * @since 0.0.0-alpha.0
     */
    slice(start?: number, end?: number): ReadOnlySlice<T>;

    /**
     * Copy the current view range into a new `Array` or typed array of the same kind.
     *
     * @returns Fresh snapshot copy of this slice's elements.
     * Bulk snapshot and scan operations on an `Array` view refuse spans longer
     * than `1 << 24` elements with a `RangeError`; view creation and `at` stay
     * O(1). A typed-array target detached or shrunk below the fixed range also
     * throws `RangeError`.
     * @example
     * ```ts
     * import { readonlySlice } from "vael:slices";
     *
     * const copy = readonlySlice([10, 20, 30], 0, 2).copy();
     * console.log(copy); // [10, 20]
     * ```
     * @since 0.0.0-alpha.0
     */
    copy(): SliceCopy<T>;

    /**
     * Alias of `copy()` matching the character-view snapshot method.
     *
     * @returns New snapshot array or intrinsic typed array.
     * @throws {RangeError} when the target no longer covers the fixed range, or
     * when an Array view exceeds the bounded bulk span.
     * @example
     * ```ts
     * import { slice } from "vael:slices";
     *
     * const view = slice([1, 2, 3]);
     * console.log(view.toArray()); // [1, 2, 3]
     * ```
     * @since 0.0.0-alpha.0
     */
    toArray(): SliceCopy<T>;

    /**
     * Return the first view index strictly equal (`===`) to `value`, or `-1`.
     * Array views longer than `1 << 24` elements throw `RangeError`.
     *
     * @param value Element value to search for.
     * @returns First matching index in `0 <= index < length`, or `-1`.
     * @example
     * ```ts
     * import { readonlySlice } from "vael:slices";
     *
     * const ro = readonlySlice([10, 20, 30]);
     * console.log(ro.indexOf(20)); // 1
     * ```
     * @since 0.0.0-alpha.0
     */
    indexOf(value: SliceElement<T>): number;

    /**
     * Return `true` if any view element matches `value` under SameValueZero (`NaN` matches).
     * Array views longer than `1 << 24` elements throw `RangeError`.
     *
     * @param value Element value to search for.
     * @returns `true` if present in this view.
     * @example
     * ```ts
     * import { readonlySlice } from "vael:slices";
     *
     * const ro = readonlySlice(["x", "y", "z"]);
     * console.log(ro.includes("y")); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    includes(value: SliceElement<T>): boolean;

    /**
     * Iterate current elements in view order.
     *
     * @returns Iterator over elements in view order.
     * @example
     * ```ts
     * import { readonlySlice } from "vael:slices";
     *
     * const items = [...readonlySlice([1, 2, 3], 1)];
     * console.log(items); // [2, 3]
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.iterator](): IterableIterator<SliceElement<T>>;
  }

  /**
   * Mutable live view over Unicode code points in a caller-owned `Uint32Array`.
   *
   * `toUpper()`/`toLower()` apply Unicode 16.0 simple, non-expanding mappings:
   * `"straße"` becomes `"STRAßE"`, Greek final sigma and Turkish dotted-I are
   * not contextually remapped, and `İ` is left unchanged. Use
   * `toString().toUpperCase()` for full `String` mappings. There are no index
   * properties (use `at(index)`), and `length` is a getter. Snapshot with
   * `toArray()` or `copy()`.
   *
   * @since 0.0.0-alpha.0
   */
  export class CharSlice {
    /**
     * Construct a `CharSlice` over `buffer[start..end)`.
     *
     * @param buffer Genuine `Uint32Array` holding Unicode code points.
     * @param start Inclusive start code-point index (default `0`).
     * @param end Exclusive end code-point index (default `buffer.length`).
     * @throws {TypeError} when `buffer` is not a genuine `Uint32Array` or a bound is not a number.
     * @throws {RangeError} when bounds are invalid or out of range.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const buf = new Uint32Array([0x68, 0x69]);
     * const cs = new CharSlice(buf);
     * console.log(cs.toString()); // "hi"
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(buffer: Uint32Array, start?: number, end?: number);

    /**
     * Allocate a `Uint32Array` of code points from `text` (combining surrogate
     * pairs) and return a `CharSlice` over it.
     *
     * @param text Source JavaScript string.
     * @returns Mutable `CharSlice` backed by a newly allocated `Uint32Array`.
     * @throws {TypeError} when `text` is not a string.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("abc");
     * console.log(cs.toUpper().toString()); // "ABC"
     * ```
     * @since 0.0.0-alpha.0
     */
    static fromString(text: string): CharSlice;

    /** Fixed number of code points in the view. @since 0.0.0-alpha.0 */
    readonly length: number;

    /** Whether `length === 0`. @since 0.0.0-alpha.0 */
    readonly isEmpty: boolean;

    /**
     * Read the code point at view index `index`.
     *
     * @param index Zero-based code-point index in `0 <= index < length`.
     * @returns Numeric Unicode code point at `index`.
     * @throws {TypeError} when `index` is not a number.
     * @throws {RangeError} when `index` is out of range.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("abc");
     * console.log(cs.at(0)); // 0x61
     * ```
     * @since 0.0.0-alpha.0
     */
    at(index: number): number;

    /**
     * Write a Unicode code point (or lone surrogate code unit) `value`
     * (`0..=0x10FFFF`) at view index `index`.
     *
     * @param index Zero-based code-point index, `0 <= index < length`.
     * @param value Integer in `0..=0x10FFFF`; surrogates are stored so lone
     * surrogates round-trip through `toString()`.
     * @returns `this` for chaining.
     * @throws {TypeError} when `index` or `value` is not a number.
     * @throws {RangeError} when `index` or `value` is out of range, or the
     * underlying buffer was detached/shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("cat");
     * cs.set(0, "b".codePointAt(0)!);
     * console.log(cs.toString()); // "bat"
     * ```
     * @since 0.0.0-alpha.0
     */
    set(index: number, value: number): this;

    /**
     * Return a nested mutable `CharSlice` over `[start, end)` relative to this view.
     *
     * @param start Inclusive start index relative to this view (default `0`).
     * @param end Exclusive end index relative to this view (default `this.length`).
     * @returns Nested mutable `CharSlice`.
     * @throws {TypeError} when a bound is not a number.
     * @throws {RangeError} when bounds are invalid or out of range.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("hello");
     * cs.slice(0, 1).toUpper();
     * console.log(cs.toString()); // "Hello"
     * ```
     * @since 0.0.0-alpha.0
     */
    slice(start?: number, end?: number): CharSlice;

    /**
     * Map every Unicode scalar value in place using `vael:chars` `toUpper`.
     * Expanding mappings and surrogates are left unchanged.
     *
     * @returns `this` for chaining.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("vael");
     * console.log(cs.toUpper().toString()); // "VAEL"
     * ```
     * @since 0.0.0-alpha.0
     */
    toUpper(): this;

    /**
     * Alias of `toUpper()` naming the simple-mapping semantics.
     *
     * @returns `this` for chaining.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("abc");
     * console.log(cs.applySimpleUpper().toString()); // "ABC"
     * ```
     * @since 0.0.0-alpha.0
     */
    applySimpleUpper(): this;

    /**
     * Map every Unicode scalar value in place using `vael:chars` `toLower`.
     * Expanding mappings and surrogates are left unchanged.
     *
     * @returns `this` for chaining.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("VAEL");
     * console.log(cs.toLower().toString()); // "vael"
     * ```
     * @since 0.0.0-alpha.0
     */
    toLower(): this;

    /**
     * Alias of `toLower()` naming the simple-mapping semantics.
     *
     * @returns `this` for chaining.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("ABC");
     * console.log(cs.applySimpleLower().toString()); // "abc"
     * ```
     * @since 0.0.0-alpha.0
     */
    applySimpleLower(): this;

    /**
     * Build a new JavaScript string from the view's code points.
     *
     * @returns Decoded string representing the slice's code points.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view, or a value exceeds `0x10FFFF`.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const cs = CharSlice.fromString("hello");
     * console.log(cs.slice(1, 4).toString()); // "ell"
     * ```
     * @since 0.0.0-alpha.0
     */
    toString(): string;

    /**
     * Copy the view's code points into a new `Uint32Array`.
     *
     * @returns New `Uint32Array` snapshot of code points.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const codes = CharSlice.fromString("AB").toArray();
     * console.log(codes); // Uint32Array(2) [ 65, 66 ]
     * ```
     * @since 0.0.0-alpha.0
     */
    toArray(): Uint32Array;

    /**
     * Snapshot alias of `toArray()`.
     *
     * @returns New `Uint32Array` snapshot of code points.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const copy = CharSlice.fromString("ab").copy();
     * console.log(copy); // Uint32Array(2) [ 97, 98 ]
     * ```
     * @since 0.0.0-alpha.0
     */
    copy(): Uint32Array;

    /**
     * Return the first view index whose code point is strictly equal to `value`, or `-1`.
     *
     * @param value Code point value to search for.
     * @returns Zero-based index or `-1`.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * console.log(CharSlice.fromString("abc").indexOf(98)); // 1
     * ```
     * @since 0.0.0-alpha.0
     */
    indexOf(value: number): number;

    /**
     * Return whether any code point equals `value` under SameValueZero.
     *
     * @param value Code point value to search for.
     * @returns `true` when present.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * console.log(CharSlice.fromString("abc").includes(99)); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    includes(value: number): boolean;

    /**
     * Iterate code points in view order.
     *
     * @returns Iterator over numeric code points.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * for (const cp of CharSlice.fromString("ab")) {
     *   console.log(cp);
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.iterator](): IterableIterator<number>;
  }

  /**
   * Read-only live view over Unicode code points in a caller-owned `Uint32Array`.
   *
   * No index properties (use `at(index)`); `length` is a getter. Snapshot with
   * `toArray()` or `copy()`, identify with `Object.prototype.toString`/`isSlice`.
   *
   * @since 0.0.0-alpha.0
   */
  export class ReadOnlyCharSlice {
    /**
     * Construct a `ReadOnlyCharSlice` over `buffer[start..end)`.
     *
     * @param buffer Genuine `Uint32Array` holding Unicode code points.
     * @param start Inclusive start code-point index (default `0`).
     * @param end Exclusive end code-point index (default `buffer.length`).
     * @throws {TypeError} when `buffer` is not a genuine `Uint32Array` or a bound is not a number.
     * @throws {RangeError} when bounds are invalid or out of range.
     * @example
     * ```ts
     * import { ReadOnlyCharSlice } from "vael:slices";
     *
     * const buf = new Uint32Array([0x41, 0x42, 0x43]);
     * const ro = new ReadOnlyCharSlice(buf, 1, 3);
     * console.log(ro.toString()); // "BC"
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(buffer: Uint32Array, start?: number, end?: number);

    /**
     * Allocate a `Uint32Array` of code points from `text` and return a `ReadOnlyCharSlice` over it.
     *
     * @param text Source JavaScript string.
     * @returns Read-only `ReadOnlyCharSlice` backed by a newly allocated `Uint32Array`.
     * @throws {TypeError} when `text` is not a string.
     * @example
     * ```ts
     * import { ReadOnlyCharSlice } from "vael:slices";
     *
     * const ro = ReadOnlyCharSlice.fromString("hello");
     * console.log(ro.length); // 5
     * ```
     * @since 0.0.0-alpha.0
     */
    static fromString(text: string): ReadOnlyCharSlice;

    /** Fixed number of code points in the view. @since 0.0.0-alpha.0 */
    readonly length: number;

    /** Whether `length === 0`. @since 0.0.0-alpha.0 */
    readonly isEmpty: boolean;

    /**
     * Read the code point at view index `index`.
     *
     * @param index Zero-based code-point index in `0 <= index < length`.
     * @returns Numeric Unicode code point at `index`.
     * @throws {TypeError} when `index` is not a number.
     * @throws {RangeError} when `index` is out of range.
     * @example
     * ```ts
     * import { ReadOnlyCharSlice } from "vael:slices";
     *
     * const ro = ReadOnlyCharSlice.fromString("xyz");
     * console.log(ro.at(1)); // 0x79
     * ```
     * @since 0.0.0-alpha.0
     */
    at(index: number): number;

    /**
     * Return a nested `ReadOnlyCharSlice` over `[start, end)` relative to this view.
     *
     * @param start Inclusive start index relative to this view (default `0`).
     * @param end Exclusive end index relative to this view (default `this.length`).
     * @returns Nested `ReadOnlyCharSlice`.
     * @throws {TypeError} when a bound is not a number.
     * @throws {RangeError} when bounds are invalid or out of range.
     * @example
     * ```ts
     * import { ReadOnlyCharSlice } from "vael:slices";
     *
     * const ro = ReadOnlyCharSlice.fromString("abcdef");
     * console.log(ro.slice(2, 5).toString()); // "cde"
     * ```
     * @since 0.0.0-alpha.0
     */
    slice(start?: number, end?: number): ReadOnlyCharSlice;

    /**
     * Build a new JavaScript string from the view's code points.
     *
     * @returns Decoded string representing the slice's code points.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view, or a value exceeds `0x10FFFF`.
     * @example
     * ```ts
     * import { ReadOnlyCharSlice } from "vael:slices";
     *
     * const ro = ReadOnlyCharSlice.fromString("vael");
     * console.log(ro.toString()); // "vael"
     * ```
     * @since 0.0.0-alpha.0
     */
    toString(): string;

    /**
     * Copy the view's code points into a new `Uint32Array`.
     *
     * @returns New `Uint32Array` snapshot of code points.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { ReadOnlyCharSlice } from "vael:slices";
     *
     * const arr = ReadOnlyCharSlice.fromString("hi").toArray();
     * console.log(arr); // Uint32Array(2) [ 104, 105 ]
     * ```
     * @since 0.0.0-alpha.0
     */
    toArray(): Uint32Array;

    /**
     * Snapshot alias of `toArray()`.
     *
     * @returns New `Uint32Array` snapshot of code points.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * const copy = CharSlice.fromString("ab").copy();
     * console.log(copy); // Uint32Array(2) [ 97, 98 ]
     * ```
     * @since 0.0.0-alpha.0
     */
    copy(): Uint32Array;

    /**
     * Return the first view index whose code point is strictly equal to `value`, or `-1`.
     *
     * @param value Code point value to search for.
     * @returns Zero-based index or `-1`.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * console.log(CharSlice.fromString("abc").indexOf(98)); // 1
     * ```
     * @since 0.0.0-alpha.0
     */
    indexOf(value: number): number;

    /**
     * Return whether any code point equals `value` under SameValueZero.
     *
     * @param value Code point value to search for.
     * @returns `true` when present.
     * @throws {RangeError} when the underlying buffer was detached or shrunk past the view.
     * @example
     * ```ts
     * import { CharSlice } from "vael:slices";
     *
     * console.log(CharSlice.fromString("abc").includes(99)); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    includes(value: number): boolean;

    /**
     * Iterate code points in view order.
     *
     * @returns Iterator over numeric code points.
     * @example
     * ```ts
     * import { ReadOnlyCharSlice } from "vael:slices";
     *
     * const cps = [...ReadOnlyCharSlice.fromString("ok")];
     * console.log(cps); // [111, 107]
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.iterator](): IterableIterator<number>;
  }

  /**
   * Create a mutable live `Slice` over `target[start..end)`.
   *
   * @param target Live `Array` or genuine typed array.
   * @param start Inclusive start index (default `0`).
   * @param end Exclusive end index (default `target.length`).
   * @returns Mutable `Slice<T>` view.
   * @throws {TypeError} when `target` is invalid or a bound is not a number.
   * @throws {RangeError} when bounds are invalid or out of range.
   * @example
   * ```ts
   * import { slice } from "vael:slices";
   *
   * const buf = new Uint8Array([1, 2, 3, 4]);
   * const head = slice(buf, 0, 2);
   * head.set(1, 20);
   * console.log(buf[1]); // 20
   * ```
   * @since 0.0.0-alpha.0
   */
  export function slice<T extends SliceTarget>(target: T, start?: number, end?: number): Slice<T>;

  /**
   * Create a read-only live `ReadOnlySlice` over `target[start..end)`.
   *
   * @param target Live `Array` or genuine typed array.
   * @param start Inclusive start index (default `0`).
   * @param end Exclusive end index (default `target.length`).
   * @returns Read-only `ReadOnlySlice<T>` view.
   * @throws {TypeError} when `target` is invalid or a bound is not a number.
   * @throws {RangeError} when bounds are invalid or out of range.
   * @example
   * ```ts
   * import { readonlySlice } from "vael:slices";
   *
   * const ro = readonlySlice([10, 20, 30, 40], 1, 3);
   * console.log(ro.at(0), ro.length); // 20 2
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readonlySlice<T extends SliceTarget>(
    target: T,
    start?: number,
    end?: number,
  ): ReadOnlySlice<T>;

  /**
   * Create a mutable `CharSlice` over `buffer[start..end)`.
   *
   * @param buffer Genuine `Uint32Array` of Unicode code points.
   * @param start Inclusive start code-point index (default `0`).
   * @param end Exclusive end code-point index (default `buffer.length`).
   * @returns Mutable `CharSlice` view.
   * @throws {TypeError} when `buffer` is invalid or a bound is not a number.
   * @throws {RangeError} when bounds are invalid or out of range.
   * @example
   * ```ts
   * import { charSlice } from "vael:slices";
   *
   * const buf = new Uint32Array([0x61, 0x62, 0x63]);
   * charSlice(buf, 0, 2).toUpper();
   * console.log(charSlice(buf).toString()); // "ABc"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function charSlice(buffer: Uint32Array, start?: number, end?: number): CharSlice;

  /**
   * Create a mutable `CharSlice` by allocating a code-point buffer from `text`.
   *
   * @param text Source string.
   * @param start Inclusive start code-point index (default `0`).
   * @param end Exclusive end code-point index (default code-point length).
   * @returns Mutable `CharSlice` view over the new buffer.
   * @throws {TypeError} when `text` is not a string or a bound is not a number.
   * @throws {RangeError} when bounds are invalid or out of range.
   * @example
   * ```ts
   * import { charSlice } from "vael:slices";
   *
   * console.log(charSlice("abc").toString()); // "abc"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function charSlice(text: string, start?: number, end?: number): CharSlice;

  /**
   * Create a read-only `ReadOnlyCharSlice` over `buffer[start..end)`.
   *
   * @param buffer Genuine `Uint32Array` of Unicode code points.
   * @param start Inclusive start code-point index (default `0`).
   * @param end Exclusive end code-point index (default `buffer.length`).
   * @returns Read-only `ReadOnlyCharSlice` view.
   * @throws {TypeError} when `buffer` is invalid or a bound is not a number.
   * @throws {RangeError} when bounds are invalid or out of range.
   * @example
   * ```ts
   * import { readonlyCharSlice } from "vael:slices";
   *
   * const buf = new Uint32Array([0x76, 0x61, 0x65, 0x6c]);
   * console.log(readonlyCharSlice(buf, 0, 2).toString()); // "va"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readonlyCharSlice(
    buffer: Uint32Array,
    start?: number,
    end?: number,
  ): ReadOnlyCharSlice;

  /**
   * Create a read-only `ReadOnlyCharSlice` from a string.
   *
   * @param text Source string.
   * @param start Inclusive start code-point index (default `0`).
   * @param end Exclusive end code-point index (default code-point length).
   * @returns Read-only character view over a newly allocated buffer.
   * @throws {TypeError} when `text` is not a string or a bound is not a number.
   * @throws {RangeError} when bounds are invalid or out of range.
   * @example
   * ```ts
   * import { readonlyCharSlice } from "vael:slices";
   *
   * console.log(readonlyCharSlice("abc").toString()); // "abc"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readonlyCharSlice(
    text: string,
    start?: number,
    end?: number,
  ): ReadOnlyCharSlice;

  /**
   * Return `true` when `value` is any `Slice`, `ReadOnlySlice`, `CharSlice`,
   * or `ReadOnlyCharSlice` view.
   *
   * @param value Value to test.
   * @returns Whether `value` is a slice view.
   * @example
   * ```ts
   * import { isSlice, slice } from "vael:slices";
   *
   * console.log(isSlice(slice([1, 2]))); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isSlice(value: unknown): boolean;
}
