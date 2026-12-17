/**
 * Human-readable value inspection for debugging and diagnostic output.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Formats primitives, objects, arrays, maps, sets, typed arrays, dates,
 * regular expressions, errors, symbols, and circular references.
 *
 * @example
 * ```ts
 * import { inspect } from "vael:fmt/inspect";
 *
 * console.log(inspect({ user: "alice", scores: [95, 87, 92] }));
 * console.log(inspect({ b: 1, a: 2 }, { sorted: true, compact: true }));
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:fmt/inspect" {
  /**
   * Formatting options accepted by `inspect`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface InspectOptions {
    /**
     * Include ANSI color sequences in formatted output. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    colors?: boolean;

    /**
     * Collapse nested objects onto fewer lines when `true`, or force multi-line
     * expansion when `false`.
     *
     * @since 0.0.0-alpha.2
     */
    compact?: boolean;

    /**
     * Maximum recursion depth when formatting nested objects and collections.
     * Defaults to `4`.
     *
     * @since 0.0.0-alpha.2
     */
    depth?: number;

    /**
     * Maximum line length before breaking collections across multiple lines.
     * Defaults to `80`.
     *
     * @since 0.0.0-alpha.2
     */
    breakLength?: number;

    /**
     * Escape control characters in string values. Defaults to `true`.
     *
     * @since 0.0.0-alpha.2
     */
    escapeSequences?: boolean;

    /**
     * Maximum number of array, `Map`, `Set`, or object entries to display
     * before truncating. Defaults to `100`.
     *
     * @since 0.0.0-alpha.2
     */
    iterableLimit?: number;

    /**
     * Sort object property keys by UTF-16 code unit (locale-independent), with
     * symbol keys after string keys. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    sorted?: boolean;

    /**
     * Append a trailing comma on multi-line objects and arrays. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    trailingComma?: boolean;

    /**
     * Invoke getter properties when inspecting objects instead of printing
     * `[Getter]`. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    getters?: boolean;

    /**
     * Include non-enumerable and symbol-keyed properties. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    showHidden?: boolean;

    /**
     * Truncate string values longer than this character count with `"..."`.
     *
     * @since 0.0.0-alpha.2
     */
    strAbbreviateSize?: number;
  }

  /**
   * Format any JavaScript value into a human-readable diagnostic string.
   *
   * Handles circular references safely (`[Circular]`), respects `depth` and
   * `iterableLimit`, and avoids invoking getters unless `options.getters` is `true`.
   *
   * Rendered output, recursion depth, and rendered node/entry counts are
   * bounded, and arrays/typed arrays use bounded index scans. Discovering the
   * own keys of a plain object necessarily uses the only non-prototype-walking
   * key primitives JS provides (`Object.keys`/`Reflect.ownKeys`), so
   * plain-object own-key discovery is O(number of own keys) even though only a
   * bounded prefix is rendered.
   *
   * @param value Any value to inspect.
   * @param options Optional formatting configuration.
   * @returns Formatted string representation of `value`.
   * @throws {TypeError} when `options` is not a plain object or an option has
   * the wrong type.
   * @throws {RangeError} when a numeric option is negative, non-integer, or
   * `NaN`.
   * @example
   * ```ts
   * import { inspect } from "vael:fmt/inspect";
   *
   * console.log(inspect("hello")); // "'hello'"
   * console.log(inspect(new Map([["k", 1]]))); // "Map(1) { 'k' => 1 }"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function inspect(value: unknown, options?: InspectOptions): string;
  /**
   * Enable or disable ANSI colors in `%i`/`%I` formatting for this realm.
   *
   * @param noColor `true` disables colors; `false` forces them on.
   * @throws {TypeError} when `noColor` is not a boolean.
   * @example
   * ```ts
   * import { inspect, setNoColor } from "vael:fmt/inspect";
   *
   * setNoColor(true);
   * console.log(inspect({ ok: true }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setNoColor(noColor: boolean): void;

}
