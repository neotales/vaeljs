/**
 * Go-style HTTP/1.1 server, ServeMux router, middleware, and immutable request/response types.
 *
 * Available in the `vjs` (`vaeljs`) runtime only; absent in `vjs-lite`.
 * Provides Go 1.22+ `ServeMux` pattern routing, composable middleware,
 * immutable `HttpRequest` / `HttpResponse` objects, zero-socket `.fetch()`
 * dispatch, and a `hyper` / `tokio` HTTP/1.1 server via `serve()`.
 *
 * @example
 * ```ts
 * import { createRouter, json, recover, requestId } from "vael:http";
 *
 * const router = createRouter();
 * router.use(recover(), requestId());
 * router.get("/users/{id}", (req) => {
 *   return json({ id: req.param("id") });
 * });
 *
 * const res = await router.fetch("/users/42");
 * console.log(res.status, res.json());
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:http" {
  /**
   * Read-only URL query or `application/x-www-form-urlencoded` parameter bag.
   *
   * @since 0.0.0-alpha.0
   */
  export interface QueryParams {
    /** Number of parameter entries. @since 0.0.0-alpha.0 */
    readonly size: number;

    /**
     * Return the first value associated with `name`, or `null` if absent.
     *
     * @param name Parameter name.
     * @returns First parameter value, or `null`.
     * @example
     * ```ts
     * import { createRouter, text } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/search", (req) => text(req.query.get("q") ?? ""));
     * const res = await router.fetch("/search?q=vael");
     * console.log(res.text()); // "vael"
     * ```
     * @since 0.0.0-alpha.0
     */
    get(name: string): string | null;

    /**
     * Return all values associated with `name` in insertion order.
     *
     * @param name Parameter name.
     * @returns Array of matching parameter values.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/items", (req) => json(req.query.getAll("tag")));
     * const res = await router.fetch("/items?tag=a&tag=b");
     * console.log(res.json()); // ["a", "b"]
     * ```
     * @since 0.0.0-alpha.0
     */
    getAll(name: string): string[];

    /**
     * Return `true` if `name` is present at least once.
     *
     * @param name Parameter name.
     * @returns `true` if `name` exists.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/items", (req) => json({ debug: req.query.has("debug") }));
     * const res = await router.fetch("/items?debug=1");
     * console.log(res.json()); // { debug: true }
     * ```
     * @since 0.0.0-alpha.0
     */
    has(name: string): boolean;

    /**
     * Iterate parameter names in insertion order.
     *
     * @returns Iterator over parameter names.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/echo", (req) => json([...req.query.keys()]));
     * const res = await router.fetch("/echo?a=1&b=2");
     * console.log(res.json()); // ["a", "b"]
     * ```
     * @since 0.0.0-alpha.0
     */
    keys(): IterableIterator<string>;

    /**
     * Iterate parameter values in insertion order.
     *
     * @returns Iterator over parameter values.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/echo", (req) => json([...req.query.values()]));
     * const res = await router.fetch("/echo?a=1&b=2");
     * console.log(res.json()); // ["1", "2"]
     * ```
     * @since 0.0.0-alpha.0
     */
    values(): IterableIterator<string>;

    /**
     * Iterate `[name, value]` pairs in insertion order.
     *
     * @returns Iterator over `[name, value]` entries.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/echo", (req) => json([...req.query.entries()]));
     * const res = await router.fetch("/echo?a=1");
     * console.log(res.json()); // [["a", "1"]]
     * ```
     * @since 0.0.0-alpha.0
     */
    entries(): IterableIterator<[string, string]>;

    /**
     * Default iterator yielding `[name, value]` pairs in insertion order.
     *
     * @returns Iterator over `[name, value]` entries.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/echo", (req) => json(Object.fromEntries(req.query)));
     * const res = await router.fetch("/echo?a=1&b=2");
     * console.log(res.json()); // { a: "1", b: "2" }
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.iterator](): IterableIterator<[string, string]>;

    /**
     * Invoke `callback` once for each `[name, value]` entry in insertion order.
     *
     * @param callback Callback receiving `(value, key, parent)`.
     * @example
     * ```ts
     * import { createRouter, text } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/log", (req) => {
     *   req.query.forEach((value, key) => console.log(key, value));
     *   return text("ok");
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    forEach(callback: (value: string, key: string, parent: QueryParams) => void): void;

    /**
     * Serialize all parameters as a URL-encoded query string.
     *
     * @returns URL-encoded query string without a leading `"?"`.
     * @example
     * ```ts
     * import { createRouter, text } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/qs", (req) => text(req.query.toString()));
     * const res = await router.fetch("/qs?a=1&b=hello+world");
     * console.log(res.text());
     * ```
     * @since 0.0.0-alpha.0
     */
    toString(): string;
  }

  /**
   * Minimal abort-signal contract accepted by `serve({ signal })`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface AbortSignalLike {
    /** Whether the signal has already been aborted. @since 0.0.0-alpha.0 */
    readonly aborted: boolean;

    /**
     * Register an `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback invoked upon abort.
     * @param options Optional listener options (`{ once }`).
     * @example
     * ```ts
     * import { serve, text } from "vael:http";
     *
     * const ac = new AbortController();
     * ac.signal.addEventListener("abort", () => console.log("shutting down"), { once: true });
     * const server = serve({ port: 0, signal: ac.signal }, () => text("ok"));
     * ac.abort();
     * await server.finished;
     * ```
     * @since 0.0.0-alpha.0
     */
    addEventListener(type: "abort", listener: () => void, options?: { once?: boolean }): void;

    /**
     * Unregister a previously registered `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Listener callback to remove.
     * @example
     * ```ts
     * import type { AbortSignalLike } from "vael:http";
     *
     * function detach(signal: AbortSignalLike, onAbort: () => void) {
     *   signal.removeEventListener?.("abort", onAbort);
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    removeEventListener?(type: "abort", listener: () => void): void;
  }

  /**
   * HTTP header collection input: either a plain object or ordered `[name, value]` pairs.
   *
   * @since 0.0.0-alpha.0
   */
  export type HeadersInit = Record<string, string | undefined> | ReadonlyArray<readonly [string, string]>;

  /**
   * Options accepted by `response`, `json`, `html`, `text`, and `noContent`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface ResponseInit {
    /** HTTP status code (`200..=599`, default `200`; informational `1xx` is rejected). @since 0.0.0-alpha.0 */
    status?: number;
    /** HTTP response headers, validated against RFC 9110 and CRLF-safe rules. @since 0.0.0-alpha.0 */
    headers?: HeadersInit;
  }

  /**
   * Supported HTTP redirect status codes.
   *
   * @since 0.0.0-alpha.0
   */
  export type RedirectStatus = 301 | 302 | 303 | 307 | 308;

  /**
   * `Set-Cookie` `SameSite` policy attribute.
   *
   * @since 0.0.0-alpha.0
   */
  export type SameSitePolicy = "Lax" | "Strict" | "None";

  /**
   * Options accepted by `setCookie` and `formatSetCookie`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface SetCookieOptions {
    /** Cookie name (RFC 6265 token, no whitespace or separators). @since 0.0.0-alpha.0 */
    name: string;
    /** Cookie value (CRLF-free). @since 0.0.0-alpha.0 */
    value: string;
    /** Optional `Path` cookie attribute. @since 0.0.0-alpha.0 */
    path?: string;
    /** Optional `Domain` cookie attribute. @since 0.0.0-alpha.0 */
    domain?: string;
    /** Optional `Max-Age` attribute in whole seconds. @since 0.0.0-alpha.0 */
    maxAge?: number;
    /** Whether to include the `HttpOnly` attribute (default `true`). @since 0.0.0-alpha.0 */
    httpOnly?: boolean;
    /** Whether to include the `Secure` attribute (default `false`). @since 0.0.0-alpha.0 */
    secure?: boolean;
    /** Optional `SameSite` attribute (`"Lax"`, `"Strict"`, or `"None"`; default `"Lax"`). @since 0.0.0-alpha.0 */
    sameSite?: SameSitePolicy;
  }

  /**
   * Immutable incoming HTTP request passed to handlers and middleware.
   *
   * @since 0.0.0-alpha.0
   */
  export class HttpRequest {
    private constructor();
    /** Uppercase HTTP request method (for example `"GET"` or `"POST"`). Live and `.fetch()` requests are uppercased. @since 0.0.0-alpha.0 */
    readonly method: string;
    /** Raw request URL or path+query string. @since 0.0.0-alpha.0 */
    readonly url: string;
    /** Normalized request pathname without query string. @since 0.0.0-alpha.0 */
    readonly path: string;
    /** Parsed read-only URL query parameters. @since 0.0.0-alpha.0 */
    readonly query: QueryParams;
    /** Lowercased frozen header map. @since 0.0.0-alpha.0 */
    readonly headers: Readonly<Record<string, string>>;
    /** Matched route path parameters (for example `{ id: "42" }`). @since 0.0.0-alpha.0 */
    readonly params: Readonly<Record<string, string>>;
    /** Parsed request `Cookie` header map. @since 0.0.0-alpha.0 */
    readonly cookies: Readonly<Record<string, string>>;
    /** Remote peer address string (for example `"127.0.0.1:54321"`). @since 0.0.0-alpha.0 */
    readonly remoteAddr: string;

    /**
     * Case-insensitive header lookup.
     *
     * @param name Header field name.
     * @returns Header value, or `undefined` if not present.
     * @example
     * ```ts
     * import { createRouter, text } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/ua", (req) => text(req.header("User-Agent") ?? "unknown"));
     * const res = await router.fetch("/ua", { headers: { "user-agent": "vael-test" } });
     * console.log(res.text()); // "vael-test"
     * ```
     * @since 0.0.0-alpha.0
     */
    header(name: string): string | undefined;

    /**
     * All values for a request header, including duplicates.
     *
     * @param name Header field name.
     * @returns Values in arrival order. Empty when the header is absent.
     * @example
     * ```ts
     * import { createRouter, text } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/echo", (req) => text(req.headerValues("x-trace").join(",")));
     * const res = await router.fetch("/echo", { headers: [["x-trace", "a"], ["x-trace", "b"]] });
     * console.log(res.text());
     * ```
     * @since 0.0.0-alpha.20
     */
    headerValues(name: string): readonly string[];

    /**
     * Route path parameter lookup.
     *
     * @param name Route wildcard parameter name.
     * @returns Captured parameter string, or `undefined` if absent.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/users/{id}", (req) => json({ id: req.param("id") }));
     * const res = await router.fetch("/users/42");
     * console.log(res.json()); // { id: "42" }
     * ```
     * @since 0.0.0-alpha.0
     */
    param(name: string): string | undefined;

    /**
     * Return a fresh copy of the raw request body bytes.
     *
     * @returns Fresh `Uint8Array` copy of the request body.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.post("/upload", (req) => json({ bytes: req.bodyBytes().byteLength }));
     * const res = await router.fetch("/upload", { method: "POST", body: "abc" });
     * console.log(res.json()); // { bytes: 3 }
     * ```
     * @since 0.0.0-alpha.0
     */
    bodyBytes(): Uint8Array;

    /**
     * Decode the request body as strict UTF-8 text.
     *
     * @returns Promise resolving to the UTF-8 request body string.
     * @throws {HttpError} with `status = 400` on invalid UTF-8 bytes.
     * @example
     * ```ts
     * import { createRouter, text } from "vael:http";
     *
     * const router = createRouter();
     * router.post("/echo", async (req) => text(await req.text()));
     * const res = await router.fetch("/echo", { method: "POST", body: "hello" });
     * console.log(res.text()); // "hello"
     * ```
     * @since 0.0.0-alpha.0
     */
    text(): Promise<string>;

    /**
     * Decode and parse a JSON request body.
     *
     * @returns Promise resolving to the parsed JSON value.
     * @throws {HttpError} with `status = 400` on invalid UTF-8 or malformed JSON.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.post("/users", async (req) => {
     *   const body = await req.json<{ name: string }>();
     *   return json({ created: body.name }, { status: 201 });
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    json<T = unknown>(): Promise<T>;

    /**
     * Decode an `application/x-www-form-urlencoded` body into `QueryParams`.
     *
     * @returns Promise resolving to parsed form parameters.
     * @throws {HttpError} with `status = 400` on invalid UTF-8 or malformed form data.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.post("/login", async (req) => {
     *   const form = await req.form();
     *   return json({ user: form.get("username") });
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    form(): Promise<QueryParams>;
  }

  /**
   * Immutable HTTP response descriptor returned by handlers and response builders.
   *
   * @since 0.0.0-alpha.0
   */
  export class HttpResponse {
    private constructor();
    /** HTTP status code (`200..=599`; 1xx is rejected). @since 0.0.0-alpha.0 */
    readonly status: number;
    /** Lowercased frozen response header map. @since 0.0.0-alpha.0 */
    readonly headers: Readonly<Record<string, string>>;
    /** Immutable response body bytes. @since 0.0.0-alpha.0 */
    readonly body: Uint8Array;

    /**
     * Case-insensitive lookup for the collapsed header value.
     *
     * @param name Header field name.
     * @returns Header value, or `undefined` if absent.
     * @example
     * ```ts
     * import { json } from "vael:http";
     *
     * const res = json({ ok: true });
     * console.log(res.header("Content-Type"));
     * ```
     * @since 0.0.0-alpha.0
     */
    header(name: string): string | undefined;

    /**
     * Case-insensitive lookup returning all header values for `name` (e.g. `set-cookie`).
     *
     * @param name Header field name.
     * @returns Array of header values in emission order.
     * @example
     * ```ts
     * import { noContent, setCookie } from "vael:http";
     *
     * let res = setCookie(noContent(), { name: "sid", value: "abc", httpOnly: true });
     * res = setCookie(res, { name: "theme", value: "dark" });
     * console.log(res.headerValues("set-cookie").length); // 2
     * ```
     * @since 0.0.0-alpha.0
     */
    headerValues(name: string): string[];

    /**
     * Return a new response with one extra header and the same body buffer.
     *
     * @example
     * ```ts
     * import { text } from "vael:http";
     *
     * const res = text("ok").withHeader("x-trace", "1");
     * console.log(res.header("x-trace"));
     * ```
     * @since 0.0.0-alpha.20
     */
    withHeader(name: string, value: string): HttpResponse;

    /**
     * Return a new response with extra headers and the same body buffer.
     *
     * @example
     * ```ts
     * import { text } from "vael:http";
     *
     * const res = text("ok").withHeaders({ "x-trace": "1" });
     * console.log(res.header("x-trace"));
     * ```
     * @since 0.0.0-alpha.20
     */
    withHeaders(headers: HeadersInit): HttpResponse;

    /**
     * Return a fresh copy of the response body bytes.
     *
     * @returns Fresh `Uint8Array` copy of the response body.
     * @example
     * ```ts
     * import { text } from "vael:http";
     *
     * const res = text("hello");
     * console.log(res.bytes().byteLength); // 5
     * ```
     * @since 0.0.0-alpha.0
     */
    bytes(): Uint8Array;

    /**
     * Decode the response body as strict UTF-8 text.
     *
     * @returns UTF-8 decoded response body string.
     * @throws {TypeError} if the response body is not valid UTF-8.
     * @example
     * ```ts
     * import { createRouter, text } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/hi", () => text("hello"));
     * const res = await router.fetch("/hi");
     * console.log(res.text()); // "hello"
     * ```
     * @since 0.0.0-alpha.0
     */
    text(): string;

    /**
     * Decode and parse the response body as JSON.
     *
     * @returns Parsed JSON value.
     * @throws {SyntaxError} if the body is not valid JSON.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/health", () => json({ ok: true }));
     * const res = await router.fetch("/health");
     * console.log(res.json<{ ok: boolean }>().ok); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    json<T = unknown>(): T;
  }

  /**
   * Per-request context passed alongside `HttpRequest` to handlers and middleware.
   *
   * @since 0.0.0-alpha.0
   */
  export interface RequestContext {
    /** Matched route path parameters. @since 0.0.0-alpha.0 */
    readonly params: Readonly<Record<string, string>>;
    /** Mutable per-request state bag shared across middleware and handler. @since 0.0.0-alpha.0 */
    readonly state: Record<string, unknown>;
    /** Remote peer address string. @since 0.0.0-alpha.0 */
    readonly remoteAddr: string;
  }

  /**
   * HTTP handler returning an `HttpResponse` or a Web `Response` (synchronously or as a `Promise`).
   *
   * Returning a Web `Response` converts it into an immutable `HttpResponse`;
   * opaque/network-error responses with `status === 0` and non-empty bodies on
   * `204`, `205`, or `304` are rejected.
   *
   * @since 0.0.0-alpha.0
   */
  export type Handler = (
    req: HttpRequest,
    ctx: RequestContext,
  ) => HttpResponse | Response | Promise<HttpResponse | Response>;

  /**
   * Composable middleware wrapping a downstream `Handler`.
   *
   * @since 0.0.0-alpha.0
   */
  export type Middleware = (next: Handler) => Handler;

  /**
   * Structured HTTP error converted into an HTTP response by `ServeMux` and `recover()`.
   *
   * @since 0.0.0-alpha.0
   */
  export class HttpError extends Error {
    /** Error name (`"HttpError"`). @since 0.0.0-alpha.0 */
    override name: "HttpError";
    /** HTTP status code (`400..=599`). @since 0.0.0-alpha.0 */
    status: number;
    /** Optional machine-readable error code. @since 0.0.0-alpha.0 */
    code?: string;
    /** Optional structured error details. @since 0.0.0-alpha.0 */
    details?: unknown;
    /** Optional extra response headers (for example `Allow` on `405`). @since 0.0.0-alpha.0 */
    headers?: Readonly<Record<string, string>>;

    /**
     * Construct an `HttpError`.
     *
     * @param status HTTP status code.
     * @param message Optional error message.
     * @param code Optional machine-readable error code.
     * @param details Optional structured error details.
     * @throws {RangeError} when `status` is not an integer between `400` and `599`.
     * @throws {TypeError} when `code` is supplied and not a string.
     * @example
     * ```ts
     * import { HttpError } from "vael:http";
     *
     * throw new HttpError(422, "Invalid payload", "VALIDATION_FAILED", {
     *   field: "email",
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(status: number, message?: string, code?: string, details?: unknown);
  }

  /**
   * Options accepted by `ServeMux.static(urlPrefix, rootDir, options)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface StaticOptions {
    /** Directory index filename (default `"index.html"`, or `null` to disable directory index). @since 0.0.0-alpha.0 */
    index?: string | null;
    /**
     * Whether dotfile path components (names starting with `.`) may be served.
     * Default `false`; when false every component, including the index file,
     * must be non-dotfile, and symlinks/reparse points are always refused.
     * @since 0.0.0-alpha.20
     */
    dotfiles?: boolean;
  }

  /**
   * Request input accepted by `ServeMux.fetch(input, init)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface FetchInput {
    /** Request URL or path+query string. @since 0.0.0-alpha.0 */
    url: string;
    /** HTTP method (default `"GET"`). @since 0.0.0-alpha.0 */
    method?: string;
    /** Request headers. @since 0.0.0-alpha.0 */
    headers?: HeadersInit;
    /** Request body string, bytes, or `null`. @since 0.0.0-alpha.0 */
    body?: string | Uint8Array | null;
    /** Synthetic remote address string for testing. @since 0.0.0-alpha.0 */
    remoteAddr?: string;
    /**
     * Overall deadline for the dispatch, in milliseconds:
     * an integer between `1` and `600000`. Default `30000` (30s), the
     * read timeout applied to streaming response bodies. The deadline
     * is absolute from the start of the call (handler and middleware
     * time counts against it, never added back); expiry rejects the
     * returned promise with a `RangeError` and cancels any in-flight
     * body read.
     * @since 0.0.0-alpha.0
     */
    readonly timeoutMs?: number;
    /**
     * `AbortSignal` cancelling the dispatch: aborting rejects the
     * returned promise and cancels any in-flight streaming body read
     * instead of leaving the call pending.
     * @since 0.0.0-alpha.0
     */
    readonly signal?: AbortSignal;
  }

  /**
   * Request init overrides accepted by `ServeMux.fetch(input, init)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface FetchInit {
    /** HTTP method override (default `"GET"`). @since 0.0.0-alpha.0 */
    method?: string;
    /** Request headers override. @since 0.0.0-alpha.0 */
    headers?: HeadersInit;
    /** Request body override. @since 0.0.0-alpha.0 */
    body?: string | Uint8Array | null;
    /** Synthetic remote address override. @since 0.0.0-alpha.0 */
    remoteAddr?: string;
    /**
     * Overall dispatch deadline in milliseconds: an integer between
     * `1` and `600000`, absolute from the start of the call (default
     * `30000`, the streaming read timeout). Expiry rejects with a
     * `RangeError` and cancels any in-flight body read. Overrides
     * `FetchInput.timeoutMs` when both are supplied.
     * @since 0.0.0-alpha.0
     */
    readonly timeoutMs?: number;
    /**
     * `AbortSignal` cancelling the dispatch: aborting rejects the
     * returned promise and cancels any in-flight streaming body read.
     * Overrides `FetchInput.signal` when both are supplied.
     * @since 0.0.0-alpha.0
     */
    readonly signal?: AbortSignal;
  }

  /**
   * Go 1.22+ `ServeMux`-style HTTP router with middleware, route groups,
   * traversal-safe static file serving, and zero-socket `.fetch()` testing.
   *
   * @since 0.0.0-alpha.0
   */
  export class ServeMux {
    /**
     * Create an empty `ServeMux` router.
     *
     * @example
     * ```ts
     * import { ServeMux, text } from "vael:http";
     *
     * const mux = new ServeMux();
     * mux.get("/health", () => text("ok"));
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor();

    /**
     * Register a Go 1.22+ pattern (`"GET /users/{id}"`, `"/files/{path...}"`, etc.).
     *
     * @param pattern Route pattern string (optional method prefix + path with `{param}` or `{rest...}` wildcards).
     * @param handler Route handler function.
     * @returns `this` for chaining.
     * @throws {TypeError} when `pattern` is not a string or `handler` is not a function.
     * @throws {Error} (`"VAEL_HTTP_INVALID_PATTERN"`, `"VAEL_HTTP_ROUTE_CONFLICT"`, `"VAEL_HTTP_ROUTE_LIMIT_EXCEEDED"`, `"VAEL_HTTP_CLOSED"`) when the pattern is invalid, conflicts, exceeds the route limit, or the router is closed.
     * @throws {Error} when called on a closed route group.
     * @example
     * ```ts
     * import { createRouter, json, text } from "vael:http";
     *
     * const router = createRouter()
     *   .handle("GET /users/{id}", (req) => json({ id: req.param("id") }))
     *   .handle("/files/{path...}", (req) => text(req.param("path") ?? ""));
     * ```
     * @since 0.0.0-alpha.0
     */
    handle(pattern: string, handler: Handler): ServeMux;

    /**
     * Register a `GET` (and automatic `HEAD`) route.
     *
     * @param path Route path pattern.
     * @param handler Route handler function.
     * @returns `this` for chaining.
     * @throws {TypeError} when `path` is invalid or `handler` is not a function.
     * @throws {Error} (`"VAEL_HTTP_INVALID_PATTERN"`, `"VAEL_HTTP_ROUTE_CONFLICT"`, `"VAEL_HTTP_ROUTE_LIMIT_EXCEEDED"`, `"VAEL_HTTP_CLOSED"`) on invalid/conflicting route or closed router/group.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/items/{id}", (req) => json({ id: req.param("id") }));
     * ```
     * @since 0.0.0-alpha.0
     */
    get(path: string, handler: Handler): ServeMux;

    /**
     * Register a `POST` route.
     *
     * @param path Route path pattern.
     * @param handler Route handler function.
     * @returns `this` for chaining.
     * @throws {TypeError} when `path` is invalid or `handler` is not a function.
     * @throws {Error} (`"VAEL_HTTP_INVALID_PATTERN"`, `"VAEL_HTTP_ROUTE_CONFLICT"`, `"VAEL_HTTP_ROUTE_LIMIT_EXCEEDED"`, `"VAEL_HTTP_CLOSED"`) on invalid/conflicting route or closed router/group.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.post("/items", async (req) => json(await req.json(), { status: 201 }));
     * ```
     * @since 0.0.0-alpha.0
     */
    post(path: string, handler: Handler): ServeMux;

    /**
     * Register a `PUT` route.
     *
     * @param path Route path pattern.
     * @param handler Route handler function.
     * @returns `this` for chaining.
     * @throws {TypeError} when `path` is invalid or `handler` is not a function.
     * @throws {Error} (`"VAEL_HTTP_INVALID_PATTERN"`, `"VAEL_HTTP_ROUTE_CONFLICT"`, `"VAEL_HTTP_ROUTE_LIMIT_EXCEEDED"`, `"VAEL_HTTP_CLOSED"`) on invalid/conflicting route or closed router/group.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.put("/items/{id}", async (req) => json({ id: req.param("id"), body: await req.json() }));
     * ```
     * @since 0.0.0-alpha.0
     */
    put(path: string, handler: Handler): ServeMux;

    /**
     * Register a `PATCH` route.
     *
     * @param path Route path pattern.
     * @param handler Route handler function.
     * @returns `this` for chaining.
     * @throws {TypeError} when `path` is invalid or `handler` is not a function.
     * @throws {Error} (`"VAEL_HTTP_INVALID_PATTERN"`, `"VAEL_HTTP_ROUTE_CONFLICT"`, `"VAEL_HTTP_ROUTE_LIMIT_EXCEEDED"`, `"VAEL_HTTP_CLOSED"`) on invalid/conflicting route or closed router/group.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.patch("/items/{id}", async (req) => json({ id: req.param("id"), patch: await req.json() }));
     * ```
     * @since 0.0.0-alpha.0
     */
    patch(path: string, handler: Handler): ServeMux;

    /**
     * Register a `DELETE` route.
     *
     * @param path Route path pattern.
     * @param handler Route handler function.
     * @returns `this` for chaining.
     * @throws {TypeError} when `path` is invalid or `handler` is not a function.
     * @throws {Error} (`"VAEL_HTTP_INVALID_PATTERN"`, `"VAEL_HTTP_ROUTE_CONFLICT"`, `"VAEL_HTTP_ROUTE_LIMIT_EXCEEDED"`, `"VAEL_HTTP_CLOSED"`) on invalid/conflicting route or closed router/group.
     * @example
     * ```ts
     * import { createRouter, noContent } from "vael:http";
     *
     * const router = createRouter();
     * router.delete("/items/{id}", () => noContent());
     * ```
     * @since 0.0.0-alpha.0
     */
    delete(path: string, handler: Handler): ServeMux;

    /**
     * Attach middleware to this router (or current route group).
     *
     * @param middlewares Middleware functions applied in left-to-right order.
     * @returns `this` for chaining.
     * @throws {TypeError} if any middleware argument is not a function.
     * @throws {Error} if called on a closed route group.
     * @example
     * ```ts
     * import { createRouter, logger, recover, requestId } from "vael:http";
     *
     * const router = createRouter();
     * router.use(recover(), requestId(), logger());
     * ```
     * @since 0.0.0-alpha.0
     */
    use(...middlewares: Middleware[]): ServeMux;

    /**
     * Mount a prefixed route group with optional group-local `.use()` middleware.
     *
     * @param prefix Path prefix for all routes registered inside `fn`.
     * @param fn Builder callback receiving the scoped `ServeMux` group.
     * @returns `this` for chaining.
     * @throws {TypeError} when `prefix` does not start with `'/'` or contains whitespace/`?`/`#`, or `fn` is not a function.
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.group("/api", (api) => {
     *   api.get("/health", () => json({ ok: true }));
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    group(prefix: string, fn: (sub: ServeMux) => void): ServeMux;

    /**
     * Serve static files from `rootDir` under `urlPrefix` with traversal/symlink protection.
     *
     * @param urlPrefix URL mount prefix (for example `"/assets"`).
     * @param rootDir Local filesystem directory root.
     * @param options Optional static serving options (`{ index }`).
     * @returns `this` for chaining.
     * @throws {TypeError} on invalid `urlPrefix`, `rootDir`, or `options`.
     * @throws {Error} (`"VAEL_HTTP_INVALID_PATH"`, `"VAEL_HTTP_INVALID_PATTERN"`, `"VAEL_HTTP_ROUTE_CONFLICT"`, `"VAEL_HTTP_ROUTE_LIMIT_EXCEEDED"`, `"VAEL_HTTP_CLOSED"`) on path/route validation failure or closed router.
     * @example
     * ```ts
     * import { createRouter } from "vael:http";
     *
     * const router = createRouter();
     * router.static("/assets", "./public");
     * ```
     * @example
     * ```ts
     * import { createRouter } from "vael:http";
     *
     * const router = createRouter();
     * router.static("/downloads", "./files", { index: null });
     * ```
     * @since 0.0.0-alpha.0
     */
    static(urlPrefix: string, rootDir: string, options?: StaticOptions): ServeMux;

    /**
     * Release the router's native slot. Idempotent.
     *
     * Abandoned muxes are also closed by a `FinalizationRegistry` backstop.
     * @example
     * ```ts
     * import { createRouter } from "vael:http";
     *
     * const router = createRouter();
     * router.close();
     * ```
     * @since 0.0.0-alpha.20
     */
    close(): void;

    /**
     * Sync disposal hook delegating to `close()`.
     * @example
     * ```ts
     * import { createRouter } from "vael:http";
     *
     * {
     *   using router = createRouter();
     *   router.get("/", () => undefined as never);
     * }
     * ```
     * @since 0.0.0-alpha.20
     */
    [Symbol.dispose](): void;

    /**
     * Dispatch a direct in-memory request through the router with zero sockets.
     *
     * @param input Request URL string or `FetchInput` descriptor.
     * @param init Optional request method, headers, body, and remote address overrides.
     * @returns Promise resolving to the produced `HttpResponse`.
     * @throws {TypeError} on invalid `input` URL/object or `init` options.
     * @throws {Error} (`"VAEL_HTTP_CLOSED"`, `"VAEL_HTTP_INVALID_HEADER"`, `"VAEL_HTTP_LIMIT"`, `"VAEL_HTTP_INTERNAL"`) when the router is closed or request headers/dispatch fail.
     * @example
     * ```ts
     * import { createRouter, text } from "vael:http";
     *
     * const router = createRouter();
     * router.get("/ping", () => text("pong"));
     * const res = await router.fetch("/ping");
     * console.log(res.status, res.text());
     * ```
     * @example
     * ```ts
     * import { createRouter, json } from "vael:http";
     *
     * const router = createRouter();
     * router.post("/echo", async (req) => json(await req.json()));
     * const res = await router.fetch("/echo", {
     *   method: "POST",
     *   headers: { "content-type": "application/json" },
     *   body: JSON.stringify({ hello: "world" }),
     * });
     * console.log(res.json());
     * ```
     * @since 0.0.0-alpha.0
     */
    fetch(input: string | FetchInput, init?: FetchInit): Promise<HttpResponse>;
  }

  /**
   * Create a new `ServeMux` router instance.
   *
   * @returns New empty `ServeMux` router.
   * @example
   * ```ts
   * import { createRouter, json } from "vael:http";
   *
   * const router = createRouter();
   * router.get("/", () => json({ hello: "vael" }));
   * const res = await router.fetch("/");
   * console.log(res.json());
   * ```
   * @example
   * ```ts
   * import { createRouter, json, recover, requestId } from "vael:http";
   *
   * const router = createRouter();
   * router.use(recover(), requestId());
   * router.group("/v1", (v1) => {
   *   v1.get("/status", () => json({ ok: true }));
   * });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function createRouter(): ServeMux;

  /**
   * Create an immutable `HttpResponse`.
   *
   * @param body Optional response body string, bytes, or `null`.
   * @param init Optional status code and headers.
   * @returns Immutable `HttpResponse`.
   * @throws {TypeError} when `init` is not an object or `body` is not a string, `Uint8Array`, or `null`.
   * @throws {RangeError} when `status` is not an integer between `100` and `599` or is `1xx`.
   * @throws {Error} (`"VAEL_HTTP_INVALID_HEADER"`) when a header name or value fails validation.
   * @example
   * ```ts
   * import { response } from "vael:http";
   *
   * const res = response("Created", {
   *   status: 201,
   *   headers: { "content-type": "text/plain; charset=utf-8" },
   * });
   * console.log(res.status, res.text());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function response(body?: string | Uint8Array | null, init?: ResponseInit): HttpResponse;

  /**
   * Create an immutable JSON `HttpResponse` (`content-type: application/json; charset=utf-8`).
   *
   * @param data JSON-serializable value.
   * @param init Optional status code and headers.
   * @returns Immutable JSON `HttpResponse`.
   * @throws {TypeError} if `data` is not JSON-serializable (`undefined`, cycles, `BigInt`, functions) or `init` is not an object.
   * @throws {RangeError} when `init.status` is not an integer between `100` and `599` or is `1xx`.
   * @throws {Error} (`"VAEL_HTTP_INVALID_HEADER"`) when a header name or value fails validation.
   * @example
   * ```ts
   * import { json } from "vael:http";
   *
   * const res = json({ ok: true }, { status: 201 });
   * console.log(res.status, res.text());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function json(data: unknown, init?: ResponseInit): HttpResponse;

  /**
   * Create an immutable HTML `HttpResponse` (`content-type: text/html; charset=utf-8`).
   *
   * @param body HTML body string.
   * @param init Optional status code and headers.
   * @returns Immutable HTML `HttpResponse`.
   * @throws {TypeError} when `body` is not a string or `init` is invalid.
   * @throws {RangeError} when `init.status` is outside `200..=599`.
   * @example
   * ```ts
   * import { html } from "vael:http";
   *
   * const res = html("<h1>Welcome</h1>");
   * console.log(res.status, res.header("content-type"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function html(body: string, init?: ResponseInit): HttpResponse;

  /**
   * Create an immutable plain-text `HttpResponse` (`content-type: text/plain; charset=utf-8`).
   *
   * @param body Plain-text body string.
   * @param init Optional status code and headers.
   * @returns Immutable plain-text `HttpResponse`.
   * @throws {TypeError} when `body` is not a string or `init` is invalid.
   * @throws {RangeError} when `init.status` is outside `200..=599`.
   * @example
   * ```ts
   * import { text } from "vael:http";
   *
   * const res = text("pong");
   * console.log(res.status, res.text());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function text(body: string, init?: ResponseInit): HttpResponse;

  /**
   * Create an immutable redirect `HttpResponse` (default `302`).
   *
   * @param location Target `Location` header URL or path (CRLF-free).
   * @param status Redirect status code (`301`, `302`, `303`, `307`, or `308`, default `302`).
   * @returns Immutable redirect `HttpResponse`.
   * @throws {TypeError} when `location` is not a non-empty string.
   * @throws {RangeError} when `status` is not `301`, `302`, `303`, `307`, or `308`.
   * @throws {Error} (`"VAEL_HTTP_INVALID_HEADER"`) when `location` contains forbidden header bytes.
   * @example
   * ```ts
   * import { redirect } from "vael:http";
   *
   * const res = redirect("/login", 303);
   * console.log(res.status, res.header("location"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function redirect(location: string, status?: RedirectStatus): HttpResponse;

  /**
   * Create an immutable `204 No Content` `HttpResponse`.
   *
   * @param init Optional headers and status override (`204`, `205`, or `304`; default `204`).
   * @returns Immutable empty `HttpResponse`.
   * @throws {TypeError} when `init` is not an object.
   * @throws {RangeError} when `init.status` is not `204`, `205`, or `304`.
   * @throws {Error} (`"VAEL_HTTP_INVALID_HEADER"`) when a header name or value fails validation.
   * @example
   * ```ts
   * import { noContent } from "vael:http";
   *
   * const res = noContent({ headers: { "x-deleted": "true" } });
   * console.log(res.status, res.body.byteLength); // 204 0
   * ```
   * @since 0.0.0-alpha.0
   */
  export function noContent(init?: ResponseInit): HttpResponse;

  /**
   * Return a new `HttpResponse` with an RFC 6265 / CRLF-safe `Set-Cookie` header appended.
   *
   * @param res Base immutable `HttpResponse`.
   * @param cookie Cookie name, value, and attributes.
   * @returns New `HttpResponse` with the `Set-Cookie` header appended.
   * @throws {TypeError} when `res` is not an `HttpResponse`, or cookie options, name, value, or attribute types are invalid.
   * @throws {RangeError} when `maxAge` is not a finite integer.
   * @throws {Error} (`"VAEL_HTTP_INVALID_COOKIE"`) when the cookie name, value, or attributes fail RFC 6265 validation.
   * @example
   * ```ts
   * import { json, setCookie } from "vael:http";
   *
   * const res = setCookie(json({ signedIn: true }), {
   *   name: "session",
   *   value: "tok_123",
   *   path: "/",
   *   httpOnly: true,
   *   sameSite: "Lax",
   * });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function setCookie(res: HttpResponse, cookie: SetCookieOptions): HttpResponse;

  /**
   * Construct an `HttpError`.
   *
   * @param status HTTP status code (`400..=599`).
   * @param message Optional error message.
   * @param code Optional machine-readable error code.
   * @param details Optional structured error details.
   * @returns New `HttpError` instance.
   * @throws {RangeError} when `status` is not an integer between `400` and `599`.
   * @throws {TypeError} when `code` is supplied and not a string.
   * @example
   * ```ts
   * import { httpError } from "vael:http";
   *
   * throw httpError(429, "Rate limit exceeded", "RATE_LIMITED", { retryAfter: 60 });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function httpError(status: number, message?: string, code?: string, details?: unknown): HttpError;

  /**
   * Construct a `400 Bad Request` `HttpError`.
   *
   * @param message Optional error message.
   * @param code Optional machine-readable error code.
   * @returns `HttpError` with `status = 400`.
   * @example
   * ```ts
   * import { badRequest } from "vael:http";
   *
   * throw badRequest("Missing query parameter 'id'", "MISSING_ID");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function badRequest(message?: string, code?: string): HttpError;

  /**
   * Construct a `401 Unauthorized` `HttpError`.
   *
   * @param message Optional error message.
   * @param code Optional machine-readable error code.
   * @returns `HttpError` with `status = 401`.
   * @example
   * ```ts
   * import { unauthorized } from "vael:http";
   *
   * throw unauthorized("Authentication required", "AUTH_REQUIRED");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function unauthorized(message?: string, code?: string): HttpError;

  /**
   * Construct a `403 Forbidden` `HttpError`.
   *
   * @param message Optional error message.
   * @param code Optional machine-readable error code.
   * @returns `HttpError` with `status = 403`.
   * @example
   * ```ts
   * import { forbidden } from "vael:http";
   *
   * throw forbidden("Admin role required", "FORBIDDEN");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function forbidden(message?: string, code?: string): HttpError;

  /**
   * Construct a `404 Not Found` `HttpError`.
   *
   * @param message Optional error message.
   * @param code Optional machine-readable error code.
   * @returns `HttpError` with `status = 404`.
   * @example
   * ```ts
   * import { notFound } from "vael:http";
   *
   * throw notFound("User not found", "USER_NOT_FOUND");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function notFound(message?: string, code?: string): HttpError;

  /**
   * Construct a `409 Conflict` `HttpError`.
   *
   * @param message Optional error message.
   * @param code Optional machine-readable error code.
   * @returns `HttpError` with `status = 409`.
   * @example
   * ```ts
   * import { conflict } from "vael:http";
   *
   * throw conflict("Email already registered", "EMAIL_TAKEN");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function conflict(message?: string, code?: string): HttpError;

  /**
   * Construct a `405 Method Not Allowed` `HttpError` with optional `Allow` methods.
   *
   * @param allow Optional list of allowed HTTP methods for the `Allow` header.
   * @param message Optional error message.
   * @returns `HttpError` with `status = 405`.
   * @throws {TypeError} when `allow` is provided and not an array of non-empty strings.
   * @example
   * ```ts
   * import { methodNotAllowed } from "vael:http";
   *
   * throw methodNotAllowed(["GET", "HEAD"]);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function methodNotAllowed(allow?: string[], message?: string): HttpError;

  /**
   * Options accepted by `recover()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface RecoverOptions {
    /** Optional error observer invoked when a downstream handler throws or rejects. @since 0.0.0-alpha.0 */
    onError?: (error: unknown, req: HttpRequest, ctx: RequestContext) => void;
  }

  /**
   * Middleware that converts `HttpError` to its response and unexpected throws to `500`.
   *
   * @param options Optional `{ onError }` observer.
   * @returns Composable `Middleware` function.
   * @throws {TypeError} when `options` is not an object or `options.onError` is not a function.
   * @example
   * ```ts
   * import { createRouter, recover } from "vael:http";
   *
   * const router = createRouter();
   * router.use(recover({ onError: (err, req) => console.error(req.path, err) }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function recover(options?: RecoverOptions): Middleware;

  /**
   * Options accepted by `requestId()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface RequestIdOptions {
    /** Request/response header name (default `"x-request-id"`). @since 0.0.0-alpha.0 */
    headerName?: string;
    /** Custom ID generator invoked when no valid incoming request ID header is present. @since 0.0.0-alpha.0 */
    generator?: () => string;
  }

  /**
   * Middleware that propagates or generates a safe `x-request-id` on `ctx.state.requestId` and the response.
   *
   * @param options Optional `{ headerName, generator }` configuration.
   * @returns Composable `Middleware` function.
   * @throws {TypeError} when `options`, `options.headerName`, or `options.generator` has an invalid type.
   * @example
   * ```ts
   * import { createRouter, json, requestId } from "vael:http";
   *
   * const router = createRouter();
   * router.use(requestId());
   * router.get("/", (_req, ctx) => json({ requestId: ctx.state.requestId }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function requestId(options?: RequestIdOptions): Middleware;

  /**
   * Structured request log record passed to `logger({ sink })`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface LogEntry {
    /** HTTP method. @since 0.0.0-alpha.0 */
    readonly method: string;
    /** Request pathname. @since 0.0.0-alpha.0 */
    readonly path: string;
    /** Response HTTP status code. @since 0.0.0-alpha.0 */
    readonly status: number;
    /** Request handling duration in milliseconds. @since 0.0.0-alpha.0 */
    readonly durationMs: number;
    /** Request ID from `ctx.state.requestId`, if set. @since 0.0.0-alpha.0 */
    readonly requestId: string | undefined;
  }

  /**
   * Options accepted by `logger()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface LoggerOptions {
    /** Custom sink receiving each `LogEntry` and its sanitized log line (defaults to `console.info`). @since 0.0.0-alpha.0 */
    sink?: (entry: LogEntry, line: string) => void;
  }

  /**
   * Middleware that logs request method, path, status, and duration.
   *
   * @param options Optional `{ sink }` configuration.
   * @returns Composable `Middleware` function.
   * @throws {TypeError} when `options` is not an object or `options.sink` is not a function.
   * @example
   * ```ts
   * import { createRouter, logger } from "vael:http";
   *
   * const router = createRouter();
   * router.use(logger({ sink: (entry) => console.log(JSON.stringify(entry)) }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function logger(options?: LoggerOptions): Middleware;

  /**
   * Options accepted by `securityHeaders()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface SecurityHeadersOptions {
    /** `X-Content-Type-Options` value (default `"nosniff"`, or `false` to omit). @since 0.0.0-alpha.0 */
    contentTypeOptions?: string | false;
    /** `X-Frame-Options` value (default `"DENY"`, or `false` to omit). @since 0.0.0-alpha.0 */
    frameOptions?: string | false;
    /** `Referrer-Policy` value (default `"no-referrer"`, or `false` to omit). @since 0.0.0-alpha.0 */
    referrerPolicy?: string | false;
  }

  /**
   * Middleware that attaches `x-content-type-options`, `x-frame-options`, and `referrer-policy` defaults.
   *
   * @param options Optional header overrides or `false` flags to disable individual headers.
   * @returns Composable `Middleware` function.
   * @throws {TypeError} when `options` is not an object or any header override is neither a string nor `false`.
   * @example
   * ```ts
   * import { createRouter, securityHeaders } from "vael:http";
   *
   * const router = createRouter();
   * router.use(securityHeaders({ frameOptions: "SAMEORIGIN" }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function securityHeaders(options?: SecurityHeadersOptions): Middleware;

  /**
   * Options accepted by `cors()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface CorsOptions {
    /** Allowed origin string, list of origins, or dynamic predicate callback. @since 0.0.0-alpha.0 */
    origin?: string | string[] | ((origin: string, req: HttpRequest) => string | boolean | null | undefined);
    /** Allowed HTTP methods for preflight responses. @since 0.0.0-alpha.0 */
    methods?: string[];
    /** Allowed request headers for preflight responses. @since 0.0.0-alpha.0 */
    allowHeaders?: string[];
    /** Response headers exposed to browser clients. @since 0.0.0-alpha.0 */
    exposeHeaders?: string[];
    /** Whether to emit `Access-Control-Allow-Credentials: true`. @since 0.0.0-alpha.0 */
    credentials?: boolean;
    /** Preflight cache duration (`Access-Control-Max-Age`) in seconds. @since 0.0.0-alpha.0 */
    maxAge?: number;
  }

  /**
   * Middleware that handles CORS preflight requests and `Access-Control-*` response headers.
   *
   * @param options Optional CORS policy configuration.
   * @returns Composable `Middleware` function.
   * @throws {TypeError} on invalid option types or combining `origin: "*"` with `credentials: true`.
   * @throws {RangeError} when `options.maxAge` is not a non-negative integer.
   * @example
   * ```ts
   * import { cors, createRouter } from "vael:http";
   *
   * const router = createRouter();
   * router.use(cors({ origin: ["https://app.example.com"], credentials: true }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function cors(options?: CorsOptions): Middleware;

  /**
   * Compose middleware functions left-to-right into a single `Middleware`.
   *
   * @param middlewares Middleware functions to compose.
   * @returns Combined `Middleware` function.
   * @throws {TypeError} if any argument is not a function.
   * @example
   * ```ts
   * import { compose, createRouter, logger, recover, requestId } from "vael:http";
   *
   * const standardStack = compose(recover(), requestId(), logger());
   * const router = createRouter();
   * router.use(standardStack);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function compose(...middlewares: Middleware[]): Middleware;

  /**
   * Options accepted by `serve(options, handlerOrMux)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface ServeOptions {
    /** Bind host IP or hostname (default `"127.0.0.1"`). @since 0.0.0-alpha.0 */
    host?: string;
    /** Bind port (`0..=65535`, default `8080`; `0` selects an ephemeral OS port). @since 0.0.0-alpha.0 */
    port?: number;
    /** Maximum accepted request body size in bytes (default `10 MiB`). @since 0.0.0-alpha.0 */
    maxBodyBytes?: number;
    /** Optional abort signal that closes the server when aborted. @since 0.0.0-alpha.0 */
    signal?: AbortSignalLike;
    /**
     * Aggregate in-flight request-body budget in bytes. Default 64 MiB.
     * Maximum 256 MiB. Exhaustion fails the request with 503.
     * @since 0.0.0-alpha.20
     */
    maxAggregateBodyBytes?: number;
    /** Response write stall deadline in milliseconds. Default 30000. Maximum 600000. @since 0.0.0-alpha.20 */
    writeTimeoutMs?: number;
    /**
     * Bound for `close()` / `finished` handler drain. Default 5000.
     * @since 0.0.0-alpha.20
     */
    shutdownTimeoutMs?: number;
    /**
     * Observes unexpected handler failures (expected `HttpError`s are mapped
     * directly and do not invoke this hook). May return an `HttpResponse` or
     * Web `Response` replacement.
     * @since 0.0.0-alpha.20
     */
    onError?: (
      error: unknown,
      req?: HttpRequest,
    ) =>
      | HttpResponse
      | Response
      | void
      | Promise<HttpResponse | Response | void>;
  }

  /**
   * Running HTTP/1.1 server handle returned by `serve()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Server {
    /** Bound host address string. @since 0.0.0-alpha.0 */
    readonly host: string;
    /** Bound TCP port (resolved ephemeral port when started with `port: 0`). @since 0.0.0-alpha.0 */
    readonly port: number;
    /** Bound `host:port` socket string. @since 0.0.0-alpha.0 */
    readonly addr: string;
    /** Base HTTP URL (for example `"http://127.0.0.1:8080"`). @since 0.0.0-alpha.0 */
    readonly url: string;
    /**
     * Gracefully stop accepting connections and close the HTTP server.
     *
     * @returns Promise resolving once shutdown finishes.
     * @example
     * ```ts
     * import { serve, text } from "vael:http";
     *
     * const server = serve({ port: 0 }, () => text("ok"));
     * console.log("Listening on", server.url);
     * await server.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    close(): Promise<void>;
    /** Promise that resolves once the server has stopped. @since 0.0.0-alpha.0 */
    readonly finished: Promise<void>;
    /**
     * Async disposal hook (`await using`) delegating to `close()`.
     *
     * @returns Promise resolving once the server has closed.
     * @example
     * ```ts
     * import { serve, text } from "vael:http";
     *
     * await using server = serve({ port: 0 }, () => text("ok"));
     * console.log(server.port);
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Start a live HTTP/1.1 server backed by `hyper` and `tokio::net::TcpListener`.
   *
   * @param handlerOrMux Request handler function or `ServeMux` router instance.
   * @returns Running `Server` handle.
   * @throws {TypeError} on invalid handler/router.
   * @throws {Error} (`"VAEL_HTTP_BIND"`, `"VAEL_HTTP_LIMIT"`, `"VAEL_HTTP_NO_EXECUTOR"`) on bind or runtime failure.
   * @example
   * ```ts
   * import { serve, text } from "vael:http";
   *
   * await using server = serve((req) => text(`Hello ${req.path}`));
   * console.log(server.url);
   * ```
   * @example
   * ```ts
   * import { createRouter, serve, text } from "vael:http";
   *
   * const router = createRouter();
   * router.get("/", () => text("ok"));
   * const ac = new AbortController();
   * const server = serve({ host: "127.0.0.1", port: 0, signal: ac.signal }, router);
   * console.log(server.url);
   * ac.abort();
   * await server.finished;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function serve(handlerOrMux: Handler | ServeMux): Server;

  /**
   * Start a live HTTP/1.1 server backed by `hyper` and `tokio::net::TcpListener` with explicit options.
   *
   * @param options Server bind host, port, body limit, and optional abort signal.
   * @param handlerOrMux Request handler function or `ServeMux` router instance.
   * @returns Running `Server` handle.
   * @throws {TypeError} on invalid options or handler/router.
   * @throws {RangeError} when `port`, `maxBodyBytes`, `maxAggregateBodyBytes`, `writeTimeoutMs`, or `shutdownTimeoutMs` is out of range.
   * @throws {Error} (`"VAEL_HTTP_BIND"`, `"VAEL_HTTP_LIMIT"`, `"VAEL_HTTP_NO_EXECUTOR"`) on bind or runtime failure.
   * @since 0.0.0-alpha.0
   */
  export function serve(options: ServeOptions, handlerOrMux: Handler | ServeMux): Server;

  /**
   * Parse an HTTP `Cookie` request header into `{ name: value }` pairs.
   *
   * @param header Raw `Cookie` header value.
   * @returns Record mapping cookie names to decoded string values.
   * @throws {TypeError} when `header` is not a string.
   * @throws {Error} (`"VAEL_HTTP_INVALID_COOKIE"`) when cookie syntax or bounds fail validation.
   * @example
   * ```ts
   * import { parseCookies } from "vael:http";
   *
   * const cookies = parseCookies("sid=abc123; theme=dark");
   * console.log(cookies.sid, cookies.theme);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function parseCookies(header: string): Record<string, string>;

  /**
   * Format and validate an RFC 6265 / CRLF-safe `Set-Cookie` header value.
   *
   * @param options Cookie name, value, and attributes.
   * @returns Formatted `Set-Cookie` header string.
   * @throws {TypeError} when cookie options, name, value, or attribute types are invalid.
   * @throws {RangeError} when `maxAge` is not a finite integer.
   * @throws {Error} (`"VAEL_HTTP_INVALID_COOKIE"`) when the cookie name, value, or attributes fail RFC 6265 validation.
   * @example
   * ```ts
   * import { formatSetCookie } from "vael:http";
   *
   * const header = formatSetCookie({
   *   name: "sid",
   *   value: "abc123",
   *   httpOnly: true,
   *   secure: true,
   *   sameSite: "Strict",
   * });
   * console.log(header);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function formatSetCookie(options: SetCookieOptions): string;
}
