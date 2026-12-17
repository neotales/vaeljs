/**
 * Pure, zero-I/O dotenv parsing, source-preserving `DotenvDocument` construction and
 * editing, expansion, and `vael:os/env` loading.
 *
 * Available identically in `vjs` (`vaeljs`), `vjs-lite` (`vaeljs-lite`), and
 * `wasm32`.
 *
 * @example
 * ```ts
 * import { load, parse, parseDocument, stringify } from "vael:dotenv";
 *
 * const parsed = parse("HOST=localhost\nPORT=8080\n");
 * console.log(parsed.HOST, parsed.PORT);
 *
 * const doc = parseDocument("# app config\nNAME='vael'\n");
 * doc.set("NAME", "vaeljs");
 * console.log(stringify(doc));
 *
 * load("APP_GREETING=hi\nAPP_BANNER=${APP_GREETING}_world\n");
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:dotenv" {
  /**
   * One-based source span inside a parsed `DotenvDocument`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface DotenvSpan {
    /** Starting line (1-based; 0 for programmatically added nodes). @since 0.0.0-alpha.8 */
    readonly line: number;
    /** Starting column (1-based; 0 for programmatically added nodes). @since 0.0.0-alpha.8 */
    readonly column: number;
    /** Ending line (1-based; 0 for programmatically added nodes). @since 0.0.0-alpha.8 */
    readonly endLine: number;
    /** Ending column (1-based; 0 for programmatically added nodes). @since 0.0.0-alpha.8 */
    readonly endColumn: number;
  }

  /**
   * Quoting style used by a dotenv assignment value.
   *
   * @since 0.0.0-alpha.8
   */
  export type DotenvQuoteStyle = "unquoted" | "single" | "double" | "raw";

  /**
   * Discriminated union representing one element of a `DotenvDocument` in
   * source order.
   *
   * @since 0.0.0-alpha.8
   */
  export type DotenvNode =
    | {
        readonly kind: "blank";
        readonly span: DotenvSpan;
      }
    | {
        readonly kind: "comment";
        readonly text: string;
        readonly span: DotenvSpan;
      }
    | {
        readonly kind: "assignment";
        readonly exported: boolean;
        readonly key: string;
        readonly value: string;
        readonly quote: DotenvQuoteStyle;
        readonly inlineComment?: string | null;
        readonly span: DotenvSpan;
      }
    | {
        readonly kind: "invalid";
        readonly text: string;
        readonly message: string;
        readonly span: DotenvSpan;
      };

  /**
   * First recoverable parse error reported by `DotenvDocument.firstInvalid()`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface DotenvInvalid {
    /** Description of the syntax problem. @since 0.0.0-alpha.8 */
    readonly message: string;
    /** Source span of the invalid line(s). @since 0.0.0-alpha.8 */
    readonly span: DotenvSpan;
  }

  /**
   * Options accepted by `load`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface LoadOptions {
    /**
     * Overwrite existing keys in `vael:os/env` when `true` (default: `false`).
     *
     * @since 0.0.0-alpha.8
     */
    override?: boolean;

    /**
     * Expand interpolated values before loading (default: `true`), or pass
     * explicit `ExpandOptions`. When `expand.commands` is enabled from
     * `load()`, an explicit `allowed` array is required; bare `commands: true`
     * is rejected with `VAEL_DOTENV_COMMANDS_REQUIRE_ALLOWLIST`.
     *
     * @since 0.0.0-alpha.8
     */
    expand?: boolean | import("vael:os/env").ExpandOptions;

    /**
     * Optional allowlist of keys to load. When set, keys outside the list are
     * refused. A key listed here also overrides the default loader-sensitive
     * denylist.
     *
     * @since 0.0.0-alpha.8
     */
    allow?: readonly string[];

    /**
     * Keys to refuse even when they appear in `allow`. Loader-sensitive names
     * such as `LD_PRELOAD`, `PATH`, `NODE_OPTIONS`, `BASH_ENV`, and `LD_*`/
     * `DYLD_*`/`BASH_FUNC_*` prefixes are refused by default unless explicitly
     * allowed. Refused keys throw `VAEL_DOTENV_KEY_REFUSED` before any write.
     *
     * @since 0.0.0-alpha.8
     */
    deny?: readonly string[];

    /**
     * Throw `VAEL_DOTENV_SYNTAX` when the source contains any invalid line
     * (default: `false`, malformed lines are ignored).
     *
     * @since 0.0.0-alpha.8
     */
    strict?: boolean;

    /**
     * Optional callback invoked once for every malformed line with its
     * diagnostic and source span before loading continues.
     *
     * @since 0.0.0-alpha.8
     */
    onInvalid?: (invalid: DotenvInvalid) => void;
  }

  /**
   * Source-preserving `DotenvDocument` keeping original order, blank lines,
   * comments, inline comments, quoting styles, and `export` prefixes.
   *
   * @since 0.0.0-alpha.8
   */
  export class DotenvDocument {
    /**
     * Create an empty `DotenvDocument`.
     *
     * @throws {TypeError} when any argument is supplied.
     * @throws {RangeError} if the per-runtime `DotenvDocument` handle limit is exceeded.
     * @example
     * ```ts
     * import { DotenvDocument } from "vael:dotenv";
     *
     * const doc = new DotenvDocument().addVariable("APP", "vael");
     * console.log(doc.toString());
     * ```
     * @since 0.0.0-alpha.8
     */
    constructor();

    /** Number of nodes in this `DotenvDocument`. @since 0.0.0-alpha.8 */
    readonly length: number;

    /** Original source string this `DotenvDocument` was parsed from. @since 0.0.0-alpha.8 */
    readonly source: string;

    /** Whether `close()` has been called. @since 0.0.0-alpha.8 */
    readonly closed: boolean;

    /**
     * Return the node at zero-based `index`, or `undefined` when out of bounds
     * (including negative indices).
     *
     * @param index Zero-based node index (an integer).
     * @returns Node at `index` or `undefined` (including for negative indices).
     * @throws {TypeError} when `index` is not an integer.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("# comment\nKEY=val\n");
     * console.log(doc.at(0)?.kind); // "comment"
     * ```
     * @since 0.0.0-alpha.8
     */
    at(index: number): DotenvNode | undefined;

    /**
     * Return all `DotenvDocument` nodes in source order.
     *
     * @returns Array of `DotenvNode` entries.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("A=1\nB=2\n");
     * console.log(doc.nodes().length); // 2
     * ```
     * @since 0.0.0-alpha.8
     */
    nodes(): DotenvNode[];

    /**
     * Alias of `nodes()` returning all `DotenvDocument` nodes in source order.
     *
     * @returns Array of `DotenvNode` entries.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("A=1\n");
     * console.log(doc.toArray().length); // 1
     * ```
     * @since 0.0.0-alpha.8
     */
    toArray(): DotenvNode[];

    /**
     * Return the value assigned to `key`, or `undefined` if absent.
     *
     * @param key Variable name.
     * @returns Value string or `undefined`.
     * @throws {TypeError} when `key` is not a string.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("HOST=localhost\n");
     * console.log(doc.get("HOST")); // "localhost"
     * ```
     * @since 0.0.0-alpha.8
     */
    get(key: string): string | undefined;

    /**
     * Check whether `key` is defined in this `DotenvDocument`.
     *
     * @param key Variable name.
     * @returns `true` if `key` is present.
     * @throws {TypeError} when `key` is not a string.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("HOST=localhost\n");
     * console.log(doc.has("HOST")); // true
     * ```
     * @since 0.0.0-alpha.8
     */
    has(key: string): boolean;

    /**
     * Update `key` in place (preserving position and quote style where valid)
     * or append a new assignment.
     *
     * @param key Variable name.
     * @param value Variable value.
     * @returns `this` for chaining.
     * @throws {TypeError} when `key` or `value` is not a string.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("PORT=80\n").set("PORT", "443");
     * console.log(doc.get("PORT")); // "443"
     * ```
     * @since 0.0.0-alpha.8
     */
    set(key: string, value: string): this;

    /**
     * Remove all assignments matching `key` while preserving surrounding comments
     * and blank lines.
     *
     * @param key Variable name to remove.
     * @returns `true` if `key` was present and removed.
     * @throws {TypeError} when `key` is not a string.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("A=1\nB=2\n");
     * console.log(doc.remove("A"), doc.has("A")); // true false
     * ```
     * @since 0.0.0-alpha.8
     */
    remove(key: string): boolean;

    /**
     * Return all unique variable keys in insertion order.
     *
     * @returns Array of variable names.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("A=1\nB=2\n");
     * console.log(doc.keys()); // ["A", "B"]
     * ```
     * @since 0.0.0-alpha.8
     */
    keys(): string[];

    /**
     * Return all full-line and inline comments in source order (without leading `#`).
     *
     * @returns Array of comment strings.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("# top\nA=1 # side\n");
     * console.log(doc.comments()); // ["top", "side"]
     * ```
     * @since 0.0.0-alpha.8
     */
    comments(): string[];

    /**
     * Append a blank line to this `DotenvDocument`.
     *
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { DotenvDocument } from "vael:dotenv";
     *
     * const doc = new DotenvDocument().addComment("env").addBlank().addVariable("A", "1");
     * console.log(doc.length); // 3
     * ```
     * @since 0.0.0-alpha.8
     */
    addBlank(): this;

    /**
     * Append a full-line `#` comment to this `DotenvDocument`.
     *
     * @param text Comment text (without leading `#`).
     * @returns `this` for chaining.
     * @throws {TypeError} when `text` is not a string.
     * @example
     * ```ts
     * import { DotenvDocument } from "vael:dotenv";
     *
     * const doc = new DotenvDocument().addComment("Database settings");
     * console.log(doc.toString()); // "# Database settings"
     * ```
     * @since 0.0.0-alpha.8
     */
    addComment(text: string): this;

    /**
     * Attach an inline comment to the preceding variable assignment, or append
     * a full-line comment if the previous node is not an assignment.
     *
     * @param text Inline comment text (without leading `#`).
     * @returns `this` for chaining.
     * @throws {TypeError} when `text` is not a string.
     * @example
     * ```ts
     * import { DotenvDocument } from "vael:dotenv";
     *
     * const doc = new DotenvDocument().addVariable("PORT", "8080").addInlineComment("HTTP port");
     * console.log(doc.toString()); // "PORT=8080 # HTTP port"
     * ```
     * @since 0.0.0-alpha.8
     */
    addInlineComment(text: string): this;

    /**
     * Append or update a `KEY=value` assignment, automatically quoting when needed.
     *
     * @param key Variable name.
     * @param value Variable value.
     * @returns `this` for chaining.
     * @throws {TypeError} when `key` or `value` is not a string.
     * @example
     * ```ts
     * import { DotenvDocument } from "vael:dotenv";
     *
     * const doc = new DotenvDocument().addVariable("GREETING", "hello world");
     * console.log(doc.toString());
     * ```
     * @since 0.0.0-alpha.8
     */
    addVariable(key: string, value: string): this;

    /**
     * Append or update an `export KEY=value` assignment.
     *
     * @param key Variable name.
     * @param value Variable value.
     * @returns `this` for chaining.
     * @throws {TypeError} when `key` or `value` is not a string.
     * @example
     * ```ts
     * import { DotenvDocument } from "vael:dotenv";
     *
     * const doc = new DotenvDocument().addExportedVariable("MODE", "prod");
     * console.log(doc.toString()); // "export MODE=prod"
     * ```
     * @since 0.0.0-alpha.8
     */
    addExportedVariable(key: string, value: string): this;

    /**
     * Apply every key from `other` into `this` using `set`.
     *
     * @param other Source `DotenvDocument` to merge from.
     * @returns `this` for chaining.
     * @throws {TypeError} when `other` is not a `DotenvDocument`.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const base = parseDocument("A=1\nB=2\n");
     * const overrides = parseDocument("B=20\nC=30\n");
     * console.log(base.merge(overrides).toObject());
     * ```
     * @since 0.0.0-alpha.8
     */
    merge(other: DotenvDocument): this;

    /**
     * Return the first recoverable parse error in this `DotenvDocument`, or `undefined`
     * when valid.
     *
     * @returns First invalid line diagnostic or `undefined`.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("OK=1\nnot-an-assignment\n");
     * console.log(doc.firstInvalid()?.span.line); // 2
     * ```
     * @since 0.0.0-alpha.8
     */
    firstInvalid(): DotenvInvalid | undefined;

    /**
     * Return all key-value pairs as a plain object in insertion order.
     *
     * @returns Plain object mapping variable names to string values.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("A=1\nB=2\n");
     * console.log(doc.toObject()); // { A: "1", B: "2" }
     * ```
     * @since 0.0.0-alpha.8
     */
    toObject(): Record<string, string>;

    /**
     * Render this `DotenvDocument` back into dotenv text preserving comments and
     * quotes. Line endings are normalized to LF (`\n`); `source` still returns
     * the original text including any CRLF.
     *
     * @returns Serialized dotenv string with LF line endings.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("# header\nA=1\n");
     * console.log(doc.toString());
     * ```
     * @since 0.0.0-alpha.8
     */
    toString(): string;

    /**
     * Render this `DotenvDocument` with `export ` prefixed on every assignment
     * line. Line endings are normalized to LF (`\n`).
     *
     * @returns Serialized dotenv string with `export` prefixes and LF line endings.
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("A=1\nB=2\n");
     * console.log(doc.toExports()); // "export A=1\nexport B=2\n"
     * ```
     * @since 0.0.0-alpha.8
     */
    toExports(): string;

    /**
     * Release this handle's native state deterministically. Idempotent. Subsequent
     * operations throw `TypeError` because the object is closed.
     *
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("A=1\n");
     * doc.close();
     * console.log(doc.closed); // true
     * ```
     * @since 0.0.0-alpha.8
     */
    close(): void;

    /**
     * Alias for `close()` with `using` / `Symbol.dispose`.
     *
     * @example
     * ```ts
     * import { parseDocument } from "vael:dotenv";
     *
     * const doc = parseDocument("A=1\n");
     * doc[Symbol.dispose]();
     * console.log(doc.closed); // true
     * ```
     * @since 0.0.0-alpha.8
     */
    [Symbol.dispose](): void;
  }

  /**
   * Parse dotenv `content` into a plain key-value record without interpolation
   * or I/O. A leading UTF-8 BOM is ignored, and an unquoted `#` starts an
   * inline comment only at the start of a value or after whitespace (`p#ss` and
   * `http://x/#f` stay literal). Malformed lines are skipped; use
   * `parseDocument().firstInvalid()` to inspect them.
   *
   * @param content Raw dotenv text (at most 16 MiB).
   * @returns Parsed key-value record.
   * @throws {TypeError} when `content` is not a string.
   * @throws {RangeError} when `content` exceeds the maximum size.
   * @example
   * ```ts
   * import { parse } from "vael:dotenv";
   *
   * console.log(parse("NAME=vael\nPORT=8080\n"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function parse(content: string): Record<string, string>;

  /**
   * Parse dotenv `content` into a source-preserving `DotenvDocument`.
   *
   * @param content Raw dotenv text (at most 16 MiB).
   * @returns Parsed `DotenvDocument`.
   * @throws {TypeError} when `content` is not a string.
   * @throws {RangeError} when `content` is too large or the per-runtime handle/byte budget is exceeded.
   * @example
   * ```ts
   * import { parseDocument } from "vael:dotenv";
   *
   * const doc = parseDocument("# config\nPORT=8080\n");
   * console.log(doc.get("PORT"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function parseDocument(content: string): DotenvDocument;

  /**
   * Serialize a key-value record or `DotenvDocument` into dotenv text.
   *
   * Keys must be valid environment variable names; invalid keys (including
   * newline-injection attempts) throw `TypeError` instead of being emitted.
   * Only plain objects (`Object.prototype` or null prototype) are accepted.
   *
   * @param data Key-value record (skipping `undefined` values) or `DotenvDocument`.
   * @returns Serialized dotenv text.
   * @throws {TypeError} when `data` is not a plain object of string/`undefined` values or a `DotenvDocument`, or a key is invalid.
   * @example
   * ```ts
   * import { stringify } from "vael:dotenv";
   *
   * console.log(stringify({ HOST: "localhost", PORT: "8080" }));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function stringify(data: Record<string, string | undefined> | DotenvDocument): string;

  /**
   * Serialize a `DotenvDocument` into dotenv text.
   *
   * @param doc Source `DotenvDocument`.
   * @returns Serialized dotenv text.
   * @throws {TypeError} when `doc` is not a `DotenvDocument`.
   * @example
   * ```ts
   * import { parseDocument, stringifyDocument } from "vael:dotenv";
   *
   * const doc = parseDocument("A=1\n");
   * console.log(stringifyDocument(doc));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function stringifyDocument(doc: DotenvDocument): string;

  /**
   * Expand interpolated variables in `data` against `data` and `vael:os/env`
   * without mutating the host environment unless `:=` / `=` explicitly stores.
   * References resolve transitively independent of key order, with cycle and
   * depth guards and bounded output.
   *
   * @param data Input key-value record.
   * @param options Optional expansion options.
   * @returns New expanded key-value record.
   * @throws {TypeError} on invalid `data` or `options`, invalid keys, or combining `commands.allowed` with `commands.shell: true`.
   * @throws {RangeError} when `commands.timeout` or `commands.maxSize` is out of range.
   * @throws {Error} (`"VAEL_DOTENV_EXPAND_CYCLE"`, `"VAEL_DOTENV_EXPAND_DEPTH"`, `"VAEL_DOTENV_LIMIT"`, `"VAEL_ENV_SYNTAX"`, `"VAEL_ENV_REQUIRED"`, `"VAEL_ENV_UNPERMITTED_COMMAND"`, `"VAEL_ENV_COMMAND_FAILED"`, `"VAEL_ENV_COMMAND_TIMEOUT"`, `"VAEL_ENV_OUTPUT_TOO_LARGE"`, `"VAEL_UNSUPPORTED_PLATFORM"`) on expansion failure or disabled `vael:os/env`.
   * @example
   * ```ts
   * import { expand } from "vael:dotenv";
   *
   * const out = expand({ HOST: "localhost", URL: "http://${HOST}:8080" });
   * console.log(out.URL); // "http://localhost:8080"
   * ```
   * @since 0.0.0-alpha.8
   */
  export function expand(
    data: Record<string, string>,
    options?: import("vael:os/env").ExpandOptions,
  ): Record<string, string>;

  /**
   * Parse (if string), expand (unless `expand: false`), and load variables into
   * `vael:os/env`, respecting `override` (default `false`). Single- and backtick-
   * quoted values stay literal; unquoted and double-quoted values expand.
   * Validation and key filtering happen before any environment write so a
   * refused key, invalid key, NUL value, or malformed strict line leaves the
   * environment unchanged.
   *
   * The returned record is the parsed/expanded input, not necessarily the exact
   * subset written (with `override: false`, existing keys are skipped).
   *
   * @param source Raw dotenv text, plain record, or `DotenvDocument`.
   * @param options Optional load and expansion options.
   * @returns Parsed and expanded key-value record.
   * @throws {TypeError} on invalid `source`, `options`, or option types.
   * @throws {RangeError} when `commands.timeout` or `commands.maxSize` is out of range.
   * @throws {Error} (`"VAEL_DOTENV_KEY_REFUSED"`, `"VAEL_DOTENV_COMMANDS_REQUIRE_ALLOWLIST"`, `"VAEL_DOTENV_SYNTAX"`, `"VAEL_ENV_INVALID_KEY"`, `"VAEL_ENV_NUL_VALUE"`, `"VAEL_ENV_SET_FAILED"`, `"VAEL_ENV_SYNTAX"`, `"VAEL_ENV_REQUIRED"`, `"VAEL_ENV_UNPERMITTED_COMMAND"`, `"VAEL_ENV_COMMAND_FAILED"`, `"VAEL_ENV_COMMAND_TIMEOUT"`, `"VAEL_ENV_OUTPUT_TOO_LARGE"`, `"VAEL_UNSUPPORTED_PLATFORM"`) on refusal, expansion, or set failure, or disabled `vael:os/env`.
   * @example
   * ```ts
   * import { load } from "vael:dotenv";
   *
   * const envVars = load("APP_NAME=vael\nAPP_URL=https://${APP_NAME}.dev\n");
   * console.log(envVars.APP_URL); // "https://vael.dev"
   * ```
   * @since 0.0.0-alpha.8
   */
  export function load(
    source: string | Record<string, string> | DotenvDocument,
    options?: LoadOptions,
  ): Record<string, string>;
}
