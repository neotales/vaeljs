/**
 * Node-compatible WHATWG `URL`, `URLSearchParams`, and `file://` path conversion helpers.
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * The WHATWG `URLPattern` global (formerly residual non-goal NURL-18) is
 * provided by both runtimes and re-exported from this module with the same
 * constructor identity as `globalThis.URLPattern`. Matching uses a bounded
 * linear-time engine: user pattern groups are never compiled with the host
 * regular-expression engine, and lookaround/backreference groups are rejected.
 *
 * @example
 * ```ts
 * import { URL, URLSearchParams, fileURLToPath, pathToFileURL } from "node:url";
 *
 * const u = new URL("https://example.com/search?q=vaeljs");
 * u.searchParams.append("mode", "fast");
 * console.log(u.toString());
 *
 * const fileUrl = pathToFileURL("/tmp/example.txt");
 * console.log(fileUrl.href, fileURLToPath(fileUrl));
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:url" {
  import type { Buffer } from "node:buffer";
  /**
   * Mutable URL query string parameter collection.
   *
   * Supports `application/x-www-form-urlencoded` parsing/serialization,
   * iteration, and live synchronization when accessed via `URL.searchParams`.
   *
   * @example
   * ```ts
   * import { URLSearchParams } from "node:url";
   *
   * const params = new URLSearchParams({ tag: "alpha", count: "2" });
   * params.append("tag", "beta");
   * console.log(params.getAll("tag")); // ["alpha", "beta"]
   * console.log(params.toString());
   * ```
   *
   * @since 0.0.0-alpha.0
   */
  export class URLSearchParams {
    /**
     * Construct a `URLSearchParams` instance.
     *
     * @param init Query string, existing `URLSearchParams`, array/iterable of `[name, value]` tuples, or key/value record.
     * @throws {TypeError} when a sequence or iterable element is not a `[name, value]` pair of length 2.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const p1 = new URLSearchParams("a=1&b=2");
     * console.log(p1.get("b")); // "2"
     * ```
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const p2 = new URLSearchParams([["tag", "js"], ["tag", "ts"]]);
     * console.log(p2.getAll("tag")); // ["js", "ts"]
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(init?: string | URLSearchParams | readonly [string, string][] | Iterable<[string, string]> | Record<string, string>);
    /**
     * Total number of search parameter entries.
     *
     * @since 0.0.0-alpha.0
     */
    readonly size: number;
    /**
     * Append a specified key/value pair as a new search parameter.
     *
     * @param name Parameter name.
     * @param value Parameter value.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("tag=a");
     * params.append("tag", "b");
     * console.log(params.toString()); // "tag=a&tag=b"
     * ```
     * @since 0.0.0-alpha.0
     */
    append(name: string, value: string): void;
    /**
     * Remove search parameters matching `name` (and optional `value`).
     *
     * @param name Parameter name to remove.
     * @param value Optional value; when provided, only entries matching both `name` and `value` are removed.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("tag=a&tag=b");
     * params.delete("tag", "a");
     * console.log(params.toString()); // "tag=b"
     * ```
     * @since 0.0.0-alpha.0
     */
    delete(name: string, value?: string): void;
    /**
     * Return the first value associated with `name`, or `null`.
     *
     * @param name Parameter name to look up.
     * @returns First matching value, or `null` if not present.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("mode=fast");
     * console.log(params.get("mode")); // "fast"
     * ```
     * @since 0.0.0-alpha.0
     */
    get(name: string): string | null;
    /**
     * Return all values associated with `name`.
     *
     * @param name Parameter name to look up.
     * @returns Array of all matching values in insertion order.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("k=1&k=2");
     * console.log(params.getAll("k")); // ["1", "2"]
     * ```
     * @since 0.0.0-alpha.0
     */
    getAll(name: string): string[];
    /**
     * Return `true` if a parameter matching `name` (and optional `value`) exists.
     *
     * @param name Parameter name to test.
     * @param value Optional value to match alongside `name`.
     * @returns `true` if a matching parameter exists, otherwise `false`.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("debug=1");
     * console.log(params.has("debug")); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    has(name: string, value?: string): boolean;
    /**
     * Set the value associated with `name` to `value`, removing duplicates.
     *
     * @param name Parameter name.
     * @param value New parameter value.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("page=1&page=2");
     * params.set("page", "3");
     * console.log(params.toString()); // "page=3"
     * ```
     * @since 0.0.0-alpha.0
     */
    set(name: string, value: string): void;
    /**
     * Sort all key/value pairs in place by key code units.
     *
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("b=2&a=1");
     * params.sort();
     * console.log(params.toString()); // "a=1&b=2"
     * ```
     * @since 0.0.0-alpha.0
     */
    sort(): void;
    /**
     * Serialize parameters as a URL query string without leading `?`.
     *
     * @returns Form-urlencoded query string.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams({ q: "hello world" });
     * console.log(params.toString()); // "q=hello+world"
     * ```
     * @since 0.0.0-alpha.0
     */
    toString(): string;
    /**
     * Invoke `callback` for each key/value pair in insertion order.
     *
     * @param callback Function called with `(value, name, parent)` for each entry.
     * @param thisArg Optional `this` binding passed to `callback`.
     * @throws {TypeError} when `callback` is not a function.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * new URLSearchParams("a=1&b=2").forEach((value, name) => {
     *   console.log(name, value);
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    forEach(callback: (value: string, name: string, parent: URLSearchParams) => void, thisArg?: unknown): void;
    /**
     * Iterate over all parameter names.
     *
     * @returns Iterator yielding each parameter name in order.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("a=1&b=2");
     * console.log([...params.keys()]); // ["a", "b"]
     * ```
     * @since 0.0.0-alpha.0
     */
    keys(): IterableIterator<string>;
    /**
     * Iterate over all parameter values.
     *
     * @returns Iterator yielding each parameter value in order.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("a=1&b=2");
     * console.log([...params.values()]); // ["1", "2"]
     * ```
     * @since 0.0.0-alpha.0
     */
    values(): IterableIterator<string>;
    /**
     * Iterate over all `[name, value]` pairs.
     *
     * @returns Iterator yielding `[name, value]` pairs in order.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * const params = new URLSearchParams("a=1&b=2");
     * console.log([...params.entries()]); // [["a", "1"], ["b", "2"]]
     * ```
     * @since 0.0.0-alpha.0
     */
    entries(): IterableIterator<[string, string]>;
    /**
     * Default `[Symbol.iterator]` yielding `[name, value]` pairs.
     *
     * @returns Iterator yielding `[name, value]` pairs in order.
     * @example
     * ```ts
     * import { URLSearchParams } from "node:url";
     *
     * for (const [k, v] of new URLSearchParams("x=1&y=2")) {
     *   console.log(k, v);
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.iterator](): IterableIterator<[string, string]>;
  }

  /**
   * WHATWG URL parser and serializer.
   *
   * Supports inputs up to 64 KiB without embedded NUL bytes.
   *
   * @example
   * ```ts
   * import { URL } from "node:url";
   *
   * const url = new URL("/docs/intro", "https://vaeljs.dev");
   * console.log(url.origin, url.pathname); // "https://vaeljs.dev" "/docs/intro"
   * ```
   *
   * @since 0.0.0-alpha.0
   */
  export class URL {
    /**
     * Construct a `URL` from `url` and optional `base`.
     *
     * @param url Absolute or relative URL string or `URL` instance.
     * @param base Optional base URL used when `url` is relative.
     * @throws {TypeError} with `code = "ERR_INVALID_URL"` when `url` or `base` is invalid, contains NUL, exceeds 64 KiB, or when called with no arguments.
     * @example
     * ```ts
     * import { URL } from "node:url";
     *
     * const u = new URL("https://example.com:8080/api?v=1");
     * console.log(u.hostname, u.port, u.pathname);
     * ```
     * @example
     * ```ts
     * import { URL } from "node:url";
     *
     * const resolved = new URL("../v2/items", "https://api.example.com/v1/users");
     * console.log(resolved.href); // "https://api.example.com/v2/items"
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(url: string | URL, base?: string | URL);
    /**
     * Full serialized URL string; assigning a new URL re-parses the entire URL.
     *
     * @since 0.0.0-alpha.0
     */
    href: string;
    /**
     * Read-only ASCII serialization of the URL's origin (`scheme://host[:port]`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly origin: string;
    /**
     * URL scheme including trailing colon (for example `"https:"`).
     *
     * @since 0.0.0-alpha.0
     */
    protocol: string;
    /**
     * Percent-encoded username portion of the URL.
     *
     * @since 0.0.0-alpha.0
     */
    username: string;
    /**
     * Percent-encoded password portion of the URL.
     *
     * @since 0.0.0-alpha.0
     */
    password: string;
    /**
     * Hostname and optional port (for example `"example.com:8080"`).
     *
     * @since 0.0.0-alpha.0
     */
    host: string;
    /**
     * Hostname without port (for example `"example.com"`).
     *
     * @since 0.0.0-alpha.0
     */
    hostname: string;
    /**
     * Decimal port string, or `""` when using the default port or none.
     *
     * @since 0.0.0-alpha.0
     */
    port: string;
    /**
     * Path component starting with `"/"` when hierarchical (for example `"/a/b"`).
     *
     * @since 0.0.0-alpha.0
     */
    pathname: string;
    /**
     * Query component including leading `"?"`, or `""` when empty.
     *
     * @since 0.0.0-alpha.0
     */
    search: string;
    /**
     * Live `URLSearchParams` view synchronized with `search`.
     *
     * @since 0.0.0-alpha.0
     */
    readonly searchParams: URLSearchParams;
    /**
     * Fragment identifier including leading `"#"`, or `""` when empty.
     *
     * @since 0.0.0-alpha.0
     */
    hash: string;
    /**
     * Return the serialized URL string (`href`).
     *
     * @returns Serialized URL string.
     * @example
     * ```ts
     * import { URL } from "node:url";
     *
     * const u = new URL("https://example.com/docs");
     * console.log(u.toString()); // "https://example.com/docs"
     * ```
     * @since 0.0.0-alpha.0
     */
    toString(): string;
    /**
     * Return the serialized URL string for JSON serialization.
     *
     * @returns Serialized URL string (`href`).
     * @example
     * ```ts
     * import { URL } from "node:url";
     *
     * const u = new URL("https://example.com/docs");
     * console.log(JSON.stringify({ endpoint: u }));
     * ```
     * @since 0.0.0-alpha.0
     */
    toJSON(): string;
    /**
     * Return `true` if `url` (with optional `base`) parses as a valid URL.
     *
     * @param url Candidate URL string or `URL` instance.
     * @param base Optional base URL string or `URL` instance.
     * @returns `true` if parsing succeeds, otherwise `false`.
     * @example
     * ```ts
     * import { URL } from "node:url";
     *
     * console.log(URL.canParse("https://vaeljs.dev")); // true
     * console.log(URL.canParse("not a url")); // false
     * ```
     * @since 0.0.0-alpha.0
     */
    static canParse(url: string | URL, base?: string | URL): boolean;
    /**
     * Parse `url` (with optional `base`), returning `null` instead of throwing if invalid.
     *
     * @param url Candidate URL string or `URL` instance.
     * @param base Optional base URL string or `URL` instance.
     * @returns Parsed `URL` instance, or `null` if invalid.
     * @example
     * ```ts
     * import { URL } from "node:url";
     *
     * const maybeUrl = URL.parse("/path", "https://vaeljs.dev");
     * console.log(maybeUrl?.href);
     * ```
     * @since 0.0.0-alpha.0
     */
    static parse(url: string | URL, base?: string | URL): URL | null;
    /**
     * Create an opaque `blob:nodedata:` object URL for `obj`, registered
     * until {@link revokeObjectURL} is called.
     *
     * @param obj `Blob` (or `File`) instance to register.
     * @returns Opaque object URL string.
     * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `obj` is not a `Blob`.
     * @example
     * ```ts
     * import { URL } from "node:url";
     *
     * const objectUrl = URL.createObjectURL(new Blob(["hello"]));
     * console.log(objectUrl.startsWith("blob:"));
     * ```
     * @since 0.0.0-alpha.19
     */
    static createObjectURL(obj: Blob): string;
    /**
     * Revoke a URL previously returned by {@link createObjectURL}. Unknown
     * strings are ignored.
     *
     * @param url Object URL string to revoke.
     * @throws {TypeError} when called with no arguments.
     * @example
     * ```ts
     * import { URL } from "node:url";
     *
     * URL.revokeObjectURL(URL.createObjectURL(new Blob(["hello"])));
     * ```
     * @since 0.0.0-alpha.19
     */
    static revokeObjectURL(url: string): void;
  }

  /**
   * Options accepted by `new URLPattern(...)`.
   *
   * @since 0.0.0-alpha.24
   */
  export interface URLPatternOptions {
    /** Match pathname, search, and hash components case-insensitively. @since 0.0.0-alpha.24 */
    ignoreCase?: boolean;
  }

  /**
   * Component patterns or base for `new URLPattern(...)`, `test(...)`, and `exec(...)`.
   *
   * @since 0.0.0-alpha.24
   */
  export interface URLPatternInit {
    /** Protocol/scheme pattern, such as `"https"` or `"http{s}?"`. @since 0.0.0-alpha.24 */
    protocol?: string;
    /** Username pattern. @since 0.0.0-alpha.24 */
    username?: string;
    /** Password pattern. @since 0.0.0-alpha.24 */
    password?: string;
    /** Hostname pattern. @since 0.0.0-alpha.24 */
    hostname?: string;
    /** Port pattern. @since 0.0.0-alpha.24 */
    port?: string;
    /** Pathname pattern. @since 0.0.0-alpha.24 */
    pathname?: string;
    /** Search pattern, with or without a leading `"?"`. @since 0.0.0-alpha.24 */
    search?: string;
    /** Hash pattern, with or without a leading `"#"`. @since 0.0.0-alpha.24 */
    hash?: string;
    /** Base URL supplying static component values for omitted parts. @since 0.0.0-alpha.24 */
    baseURL?: string;
  }

  /**
   * Input accepted by the `URLPattern` constructor, `test()`, and `exec()`.
   *
   * @since 0.0.0-alpha.24
   */
  export type URLPatternInput = string | URLPatternInit;

  /**
   * Per-component match result returned by `URLPattern.exec()`.
   *
   * @since 0.0.0-alpha.24
   */
  export interface URLPatternComponentResult {
    /** Canonical input component that matched. @since 0.0.0-alpha.24 */
    input: string;
    /** Captured groups by name or numeric index; unmatched optional groups are `undefined`. @since 0.0.0-alpha.24 */
    groups: Record<string, string | undefined>;
  }

  /**
   * Result returned by `URLPattern.exec()` on a successful match.
   *
   * @since 0.0.0-alpha.24
   */
  export interface URLPatternResult {
    /** Inputs passed to `exec()`: `[input]` or `[input, baseURL]`. @since 0.0.0-alpha.24 */
    inputs: URLPatternInput[];
    /** Protocol component result. @since 0.0.0-alpha.24 */
    protocol: URLPatternComponentResult;
    /** Username component result. @since 0.0.0-alpha.24 */
    username: URLPatternComponentResult;
    /** Password component result. @since 0.0.0-alpha.24 */
    password: URLPatternComponentResult;
    /** Hostname component result. @since 0.0.0-alpha.24 */
    hostname: URLPatternComponentResult;
    /** Port component result. @since 0.0.0-alpha.24 */
    port: URLPatternComponentResult;
    /** Pathname component result. @since 0.0.0-alpha.24 */
    pathname: URLPatternComponentResult;
    /** Search component result. @since 0.0.0-alpha.24 */
    search: URLPatternComponentResult;
    /** Hash component result. @since 0.0.0-alpha.24 */
    hash: URLPatternComponentResult;
  }

  /**
   * WHATWG `URLPattern` matcher for URL strings and component patterns.
   *
   * The same constructor is installed as `globalThis.URLPattern`. Matching
   * is performed by a bounded linear-time engine (no backtracking over
   * user-supplied groups), so adversarial patterns cannot cause
   * catastrophic regular-expression runtimes.
   *
   * Custom group patterns use a deliberate ReDoS-safe subset: lookarounds
   * (`(?=...)`, `(?!...)`, `(?<=...)`, `(?<!...)`), backreferences
   * (`\1`, `\k<...>`), and Unicode property escapes (`\p{...}`) are
   * intentionally rejected with `TypeError` to guarantee linear-time
   * Thompson NFA execution across V8, Lite, and Wasm.
   *
   * @example
   * ```ts
   * import { URLPattern } from "node:url";
   *
   * const pattern = new URLPattern({ hostname: "example.com", pathname: "/books/:id" });
   * console.log(pattern.test("https://example.com/books/42")); // true
   * console.log(pattern.exec("https://example.com/books/42")?.pathname.groups.id); // "42"
   * ```
   * @since 0.0.0-alpha.24
   */
  export class URLPattern {
    /**
     * Construct a `URLPattern` from a pattern string and a base URL, with optional options.
     *
     * @example
     * ```ts
     * import { URLPattern } from "node:url";
     *
     * const pattern = new URLPattern("https://example.com/books/:id");
     * console.log(pattern.pathname); // "/books/:id"
     * ```
     * @param input Pattern string (an init object is rejected in this overload).
     * @param baseURL Base URL used to resolve a relative pattern string.
     * @param options Matching options such as `{ ignoreCase: true }`.
     * @throws {TypeError} when called without `new`, when a base URL is combined with an init object, or when a component pattern is invalid.
     * @since 0.0.0-alpha.24
     */
    constructor(input: string, baseURL: string, options?: URLPatternOptions);
    /**
     * Construct a `URLPattern` from an init object or pattern string plus options.
     *
     * @example
     * ```ts
     * import { URLPattern } from "node:url";
     *
     * const pattern = new URLPattern({ pathname: "/books/:id" }, { ignoreCase: true });
     * console.log(pattern.test({ pathname: "/BOOKS/42" })); // true
     * ```
     * @param input Pattern string, init object, or omitted for an all-wildcard pattern.
     * @param options Matching options such as `{ ignoreCase: true }`.
     * @throws {TypeError} when called without `new` or when a component pattern is invalid.
     * @since 0.0.0-alpha.24
     */
    constructor(input?: URLPatternInput, options?: URLPatternOptions);
    /** Normalized protocol pattern string. @since 0.0.0-alpha.24 */
    readonly protocol: string;
    /** Normalized username pattern string. @since 0.0.0-alpha.24 */
    readonly username: string;
    /** Normalized password pattern string. @since 0.0.0-alpha.24 */
    readonly password: string;
    /** Normalized hostname pattern string. @since 0.0.0-alpha.24 */
    readonly hostname: string;
    /** Normalized port pattern string. @since 0.0.0-alpha.24 */
    readonly port: string;
    /** Normalized pathname pattern string. @since 0.0.0-alpha.24 */
    readonly pathname: string;
    /** Normalized search pattern string. @since 0.0.0-alpha.24 */
    readonly search: string;
    /** Normalized hash pattern string. @since 0.0.0-alpha.24 */
    readonly hash: string;
    /** Whether any component contains a custom regular-expression group. @since 0.0.0-alpha.24 */
    readonly hasRegExpGroups: boolean;
    /**
     * Test whether `input` matches this pattern.
     *
     * @example
     * ```ts
     * import { URLPattern } from "node:url";
     *
     * const pattern = new URLPattern({ pathname: "/books/:id" });
     * console.log(pattern.test("https://example.com/books/42")); // true
     * ```
     * @param input URL string or component values; defaults to `{}`.
     * @param baseURL Optional base URL for a relative string input.
     * @returns `true` when every component matches.
     * @throws {TypeError} when a base URL is combined with an object input.
     * @since 0.0.0-alpha.24
     */
    test(input?: URLPatternInput, baseURL?: string): boolean;
    /**
     * Match `input` against this pattern, returning capture groups on success.
     *
     * @example
     * ```ts
     * import { URLPattern } from "node:url";
     *
     * const pattern = new URLPattern({ pathname: "/books/:id" });
     * console.log(pattern.exec("https://example.com/books/42")?.pathname.groups.id); // "42"
     * ```
     * @param input URL string or component values; defaults to `{}`.
     * @param baseURL Optional base URL for a relative string input.
     * @returns Match result, or `null` when the input does not match or cannot be parsed.
     * @throws {TypeError} when a base URL is combined with an object input.
     * @since 0.0.0-alpha.24
     */
    exec(input?: URLPatternInput, baseURL?: string): URLPatternResult | null;
  }

  /**
   * Convert a `file://` URL string or `URL` object to a platform filesystem path.
   *
   * Enforces strict `file:` scheme, host, NUL-byte, and percent-encoded
   * separator validation (max 64 KiB): POSIX rejects `%2f` but permits
   * `%5c` (a literal backslash); Windows rejects both.
   *
   * @param url `file://` URL string or `URL` instance.
   * @returns Platform-native filesystem path string.
   * @param options Optional `{ windows }` flag forcing the Windows (`true`) or POSIX (`false`) interpretation.
   * @throws {TypeError} when `url` is not a string or `URL`.
   * @throws {TypeError} with `code = "ERR_INVALID_URL"` when `url` is malformed.
   * @throws {TypeError} with `code = "ERR_INVALID_URL_SCHEME"` when the scheme is not `file:`.
   * @throws {TypeError} with `code = "ERR_INVALID_FILE_URL_HOST"` when the host is not empty or `localhost`.
   * @throws {TypeError} with `code = "ERR_INVALID_FILE_URL_PATH"` when the path is not absolute or contains encoded separators.
   * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `url` exceeds 64 KiB.
   * @example
   * ```ts
   * import { fileURLToPath } from "node:url";
   *
   * console.log(fileURLToPath("file:///tmp/demo.txt"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function fileURLToPath(url: string | URL, options?: { windows?: boolean }): string;
  /**
   * Convert a `file://` URL to a `Buffer` containing the filesystem path
   * bytes, with the same validation as {@link fileURLToPath}. Percent
   * decoding is raw byte-oriented, so non-UTF-8 POSIX filenames round-trip
   * (for example `file:///tmp/%FF` yields a trailing `0xFF` byte).
   *
   * @param url `file://` URL string or `URL` instance.
   * @param options Optional `{ windows }` flag forcing the Windows or POSIX interpretation.
   * @returns `Buffer` with the raw bytes of the filesystem path.
   * @throws {TypeError} when `url` is invalid (see {@link fileURLToPath} codes).
   * @example
   * ```ts
   * import { fileURLToPathBuffer } from "node:url";
   *
   * console.log(fileURLToPathBuffer("file:///tmp/demo.txt").toString());
   * ```
   * @since 0.0.0-alpha.19
   */
  export function fileURLToPathBuffer(url: string | URL, options?: { windows?: boolean }): Buffer;
  /**
   * Convert a filesystem `path` to a `file://` `URL` object.
   *
   * @param path Filesystem path string (max 64 KiB); relative and empty paths resolve against the current working directory.
   * @param options Optional `{ windows }` flag forcing the Windows (`true`) or POSIX (`false`) interpretation regardless of host; absent or `undefined` uses the native platform.
   * @returns `URL` instance representing the `file://` URL for `path`.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `path` is not a string.
   * @throws {Error} with `code = "EINVAL"` when `path` contains a NUL byte.
   * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `path` exceeds 64 KiB.
   * @example
   * ```ts
   * import { pathToFileURL } from "node:url";
   *
   * const u = pathToFileURL("/tmp/demo.txt");
   * console.log(u.href);
   * // Force Windows interpretation on any host:
   * console.log(pathToFileURL("C:\\x", { windows: true }).href); // "file:///C:/x"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function pathToFileURL(path: string, options?: { windows?: boolean }): URL;

  /**
   * Legacy `url.Url` object produced by {@link parse}.
   *
   * Available in both `vjs` and `vjs-lite`, including `wasm32`.
   *
   * @since 0.0.0-alpha.12
   */
  export interface UrlObject {
    /** Scheme including the trailing colon, or `null`. @since 0.0.0-alpha.12 */
    protocol: string | null;
    /** `true` when the URL has a `//` authority, otherwise `null`. @since 0.0.0-alpha.12 */
    slashes: boolean | null;
    /** `user:password` authority, or `null`. @since 0.0.0-alpha.12 */
    auth: string | null;
    /** Hostname and optional port, or `null`. @since 0.0.0-alpha.12 */
    host: string | null;
    /** Port string, or `null`. @since 0.0.0-alpha.12 */
    port: string | null;
    /** Hostname without port, or `null`. @since 0.0.0-alpha.12 */
    hostname: string | null;
    /** Fragment including `#`, or `null`. @since 0.0.0-alpha.12 */
    hash: string | null;
    /** Query including `?`, or `null`. @since 0.0.0-alpha.12 */
    search: string | null;
    /** Query string or null-prototype object when `parseQueryString` is set. @since 0.0.0-alpha.12 */
    query: string | null | Record<string, string | string[]>;
    /** Pathname, or `null`. @since 0.0.0-alpha.12 */
    pathname: string | null;
    /** `pathname` plus `search`, or `null`. @since 0.0.0-alpha.12 */
    path: string | null;
    /** Serialized URL. @since 0.0.0-alpha.12 */
    href: string | null;
  }

  /**
   * Legacy Node.js `Url` constructor.
   *
   * Available in both `vjs` and `vjs-lite`, including `wasm32`. Calling
   * `Url()` without `new` is not supported; use {@link parse}.
   *
   * @example
   * ```ts
   * import { Url, parse } from "node:url";
   *
   * const parsed = parse("https://example.com/a");
   * console.log(parsed instanceof Url);
   * ```
   *
   * @since 0.0.0-alpha.12
   */
  export class Url implements UrlObject {
    /**
     * Create an empty legacy URL object. The constructor does not throw.
     *
     * @example
     * ```ts
     * import { Url } from "node:url";
     *
     * const empty = new Url();
     * console.log(empty.protocol, empty.href);
     * ```
     * @since 0.0.0-alpha.12
     */
    constructor();
    /** @since 0.0.0-alpha.12 */
    protocol: string | null;
    /** @since 0.0.0-alpha.12 */
    slashes: boolean | null;
    /** @since 0.0.0-alpha.12 */
    auth: string | null;
    /** @since 0.0.0-alpha.12 */
    host: string | null;
    /** @since 0.0.0-alpha.12 */
    port: string | null;
    /** @since 0.0.0-alpha.12 */
    hostname: string | null;
    /** @since 0.0.0-alpha.12 */
    hash: string | null;
    /** @since 0.0.0-alpha.12 */
    search: string | null;
    /** @since 0.0.0-alpha.12 */
    query: string | null | Record<string, string | string[]>;
    /** @since 0.0.0-alpha.12 */
    pathname: string | null;
    /** @since 0.0.0-alpha.12 */
    path: string | null;
    /** @since 0.0.0-alpha.12 */
    href: string | null;
    /**
     * Parse `urlString` into this object.
     *
     * @param urlString URL string to parse.
     * @param parseQueryString When true, `query` is a null-prototype object.
     * @param slashesDenoteHost Treat `//host/path` as an authority when true.
     * @returns This `Url` instance.
     * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `urlString` is not a string.
     * @example
     * ```ts
     * import { Url } from "node:url";
     *
     * const parsed = new Url().parse("/a/b?x=1#h");
     * console.log(parsed.pathname, parsed.query, parsed.hash);
     * ```
     * @since 0.0.0-alpha.12
     */
    parse(urlString: string, parseQueryString?: boolean, slashesDenoteHost?: boolean): this;
    /**
     * Serialize this legacy URL.
     *
     * @returns Serialized URL string.
     * @throws {TypeError} when this object cannot be serialized.
     * @example
     * ```ts
     * import { parse } from "node:url";
     *
     * console.log(parse("http://example.com/a").format());
     * ```
     * @since 0.0.0-alpha.12
     */
    format(): string;
    /**
     * Resolve `relative` against this URL.
     *
     * @param relative Relative or absolute URL string.
     * @returns Resolved URL string.
     * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `relative` is not a string.
     * @example
     * ```ts
     * import { parse } from "node:url";
     *
     * console.log(parse("http://example.com/a/b").resolve("c"));
     * ```
     * @since 0.0.0-alpha.12
     */
    resolve(relative: string): string;
    /**
     * Resolve `relative` against this URL into a new legacy `Url` object.
     *
     * @param relative Relative or absolute URL string or `Url` object.
     * @returns Resolved legacy `Url` object.
     * @example
     * ```ts
     * import { parse } from "node:url";
     *
     * console.log(parse("http://example.com/a/b").resolveObject("../c").href);
     * ```
     * @since 0.0.0-alpha.19
     */
    resolveObject(relative: string | Url): Url;
  }

  /**
   * Parse a URL with the legacy Node.js `url.parse` algorithm.
   *
   * Available in both `vjs` and `vjs-lite`, including `wasm32`. This is the
   * legacy function, distinct from `URL.parse`.
   *
   * @param urlString URL string to parse.
   * @param parseQueryString When true, `query` is a null-prototype object.
   * @param slashesDenoteHost Treat protocol-relative `//host/path` as an authority.
   * @returns Legacy {@link Url} object.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `urlString` is not a string.
   * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `urlString` exceeds 64 KiB.
   * @example
   * ```ts
   * import { parse } from "node:url";
   *
   * const relative = parse("/a/b?x=1#h");
   * console.log(relative.pathname, relative.search, relative.hash);
   * const hostRelative = parse("//example.com/path", false, true);
   * console.log(hostRelative.hostname, hostRelative.pathname);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function parse(urlString: string, parseQueryString?: boolean, slashesDenoteHost?: boolean): Url;

  /**
   * Serialize a WHATWG `URL` or a legacy URL object.
   *
   * Available in both `vjs` and `vjs-lite`, including `wasm32`. Only own
   * properties of a legacy object are read.
   *
   * @param urlObject WHATWG `URL` or legacy URL object.
   * @param options Optional WHATWG formatting flags.
   * @returns Serialized URL string.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `urlObject` is not a string or object.
   * @example
   * ```ts
   * import { URL, format, parse } from "node:url";
   *
   * console.log(format(parse("http://example.com/a?x=1")));
   * console.log(format(new URL("https://example.com/docs")));
   * ```
   * @since 0.0.0-alpha.12
   */
  export function format(
    urlObject: URL | Url | Partial<UrlObject> | string,
    options?: { auth?: boolean; fragment?: boolean; search?: boolean; unicode?: boolean },
  ): string;

  /**
   * Resolve `to` against `from` using legacy Node.js URL resolution.
   *
   * Available in both `vjs` and `vjs-lite`, including `wasm32`.
   *
   * @param from Base URL string.
   * @param to Relative or absolute URL string.
   * @returns Resolved URL string.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `from` or `to` is not a string.
   * @example
   * ```ts
   * import { resolve } from "node:url";
   *
   * console.log(resolve("http://example.com/a/b", "../c"));
   * ```
   * @since 0.0.0-alpha.12
   */
  export function resolve(from: string, to: string): string;

  /**
   * Resolve `relative` against `from` into a legacy `Url` object, without
   * serializing it to a string.
   *
   * @param from Base URL string.
   * @param to Relative or absolute URL string.
   * @returns Resolved legacy {{@link Url}} object.
   * @example
   * ```ts
   * import { resolveObject } from "node:url";
   *
   * console.log(resolveObject("http://example.com/a/b", "../c").pathname);
   * ```
   * @since 0.0.0-alpha.19
   */
  export function resolveObject(from: string, to: string | Url): Url;

  /**
   * Plain options object returned by {@link urlToHttpOptions}.
   *
   * @since 0.0.0-alpha.14
   */
  export interface HttpRequestOptions {
    /** URL protocol including trailing colon. @since 0.0.0-alpha.14 */
    protocol?: string;
    /** URL hostname with IPv6 brackets stripped. @since 0.0.0-alpha.14 */
    hostname?: string;
    /** Fragment identifier including leading `#`. @since 0.0.0-alpha.14 */
    hash?: string;
    /** Query string including leading `?`. @since 0.0.0-alpha.14 */
    search?: string;
    /** Path component of the URL. @since 0.0.0-alpha.14 */
    pathname?: string;
    /** Concatenated `pathname` and `search`. @since 0.0.0-alpha.14 */
    path?: string;
    /** Full serialized URL string. @since 0.0.0-alpha.14 */
    href?: string;
    /** Numeric port when `url.port` is non-empty. @since 0.0.0-alpha.14 */
    port?: number;
    /** Decoded `username:password` credentials when present. @since 0.0.0-alpha.14 */
    auth?: string;
  }

  /**
   * Convert an internationalized `domain` name to its Punycode ASCII form.
   *
   * Returns `""` when `domain` is empty or invalid.
   *
   * @param domain Domain string or value coerced to string.
   * @returns ASCII domain string or `""` on invalid input.
   * @throws {TypeError} `ERR_MISSING_ARGS` when called with no arguments.
   * @example
   * ```ts
   * import { domainToASCII } from "node:url";
   *
   * console.log(domainToASCII("español.com"));
   * ```
   * @since 0.0.0-alpha.14
   */
  export function domainToASCII(domain: string): string;

  /**
   * Convert a Punycode ASCII or internationalized `domain` name to Unicode.
   *
   * Returns `""` when `domain` is empty or invalid.
   *
   * @param domain Domain string or value coerced to string.
   * @returns Unicode domain string or `""` on invalid input.
   * @throws {TypeError} `ERR_MISSING_ARGS` when called with no arguments.
   * @example
   * ```ts
   * import { domainToUnicode } from "node:url";
   *
   * console.log(domainToUnicode("xn--espaol-zwa.com"));
   * ```
   * @since 0.0.0-alpha.14
   */
  export function domainToUnicode(domain: string): string;

  /**
   * Convert a WHATWG `URL` instance into an options object for `node:http` / `node:https`.
   *
   * Copies all own enumerable string and symbol properties from `url` onto the
   * returned plain object (preserving an own `"__proto__"` data property without
   * altering the prototype) before applying the normalized URL fields (`protocol`,
   * `hostname` with balanced `[...]` IPv6 brackets stripped, `hash`, `search`,
   * `pathname`, `path`, `href`, optional `port`, and optional decoded `auth`).
   *
   * @param url WHATWG `URL` or URL-like object.
   * @returns Plain request options object carrying copied own enumerable properties and normalized URL fields.
   * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `url` is not an object.
   * @example
   * ```ts
   * import { URL, urlToHttpOptions } from "node:url";
   *
   * const url = new URL("https://example.com:8443/api?v=1");
   * const opts = urlToHttpOptions(url);
   * console.log(opts.path, opts.port);
   * ```
   * @since 0.0.0-alpha.14
   */
  export function urlToHttpOptions(url: URL): HttpRequestOptions & Record<string | symbol, unknown>;

  /**
   * Default export mirroring `node:url` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** Convert a `file://` URL to a platform filesystem path. @since 0.0.0-alpha.0 */
    fileURLToPath: typeof fileURLToPath;
    /** Convert a `file://` URL to a Buffer of path bytes. @since 0.0.0-alpha.19 */
    fileURLToPathBuffer: typeof fileURLToPathBuffer;
    /** Convert a filesystem path to a `file://` `URL`. @since 0.0.0-alpha.0 */
    pathToFileURL: typeof pathToFileURL;
    /** WHATWG `URL` parser and serializer class. @since 0.0.0-alpha.0 */
    URL: typeof URL;
    /** Mutable URL query string parameter collection class. @since 0.0.0-alpha.0 */
    URLSearchParams: typeof URLSearchParams;
    /** WHATWG URL pattern matcher class. @since 0.0.0-alpha.24 */
    URLPattern: typeof URLPattern;
    /** Legacy URL parser. @since 0.0.0-alpha.12 */
    parse: typeof parse;
    /** Legacy and WHATWG URL serializer. @since 0.0.0-alpha.12 */
    format: typeof format;
    /** Legacy URL resolver. @since 0.0.0-alpha.12 */
    resolve: typeof resolve;
    /** Legacy URL resolver returning a `Url` object. @since 0.0.0-alpha.19 */
    resolveObject: typeof resolveObject;
    /** Legacy `Url` constructor. @since 0.0.0-alpha.12 */
    Url: typeof Url;
    /** Convert an internationalized domain name to ASCII. @since 0.0.0-alpha.14 */
    domainToASCII: typeof domainToASCII;
    /** Convert an ASCII or Punycode domain name to Unicode. @since 0.0.0-alpha.14 */
    domainToUnicode: typeof domainToUnicode;
    /** Convert a WHATWG `URL` into `http.request` options. @since 0.0.0-alpha.14 */
    urlToHttpOptions: typeof urlToHttpOptions;
  };
  /**
   * Default export object providing `{ fileURLToPath, pathToFileURL, URL, URLSearchParams, URLPattern, parse, format, resolve, Url }`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
