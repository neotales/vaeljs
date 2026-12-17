/**
 * Synchronous HTML5 parsing, CSS selector querying, DOM traversal, attribute
 * and `dataset` helpers, URL resolution, and safe tree manipulation.
 *
 * Available identically in `vjs` (`vaeljs`), `vjs-lite` (`vaeljs-lite`), and
 * `wasm32`. Never installed on `globalThis` — import explicitly from
 * `"vael:html"`.
 *
 * Parsed documents hold native DOM arenas inside bounded runtime handle tables
 * and implement `[Symbol.dispose]()` (`using doc = parse(html)`), freeing
 * memory deterministically when disposed.
 *
 * @example
 * ```ts
 * import { parse } from "vael:html";
 *
 * using doc = parse(
 *   '<base href="/releases/"><a class="dl" href="v1.0.0.tar.zst">Download</a>',
 *   { baseUrl: "https://example.com/pkg/" },
 * );
 * const link = doc.querySelector("a.dl");
 * console.log(link?.resolveUrl()); // "https://example.com/releases/v1.0.0.tar.zst"
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:html" {
  /**
   * Stable machine-readable `VAEL_HTML_*` error codes exposed on
   * `HtmlError.code`.
   *
   * @since 0.0.0-alpha.8
   */
  export type HtmlErrorCode =
    | "VAEL_HTML_DISPOSED"
    | "VAEL_HTML_INVALID_DOCUMENT"
    | "VAEL_HTML_INVALID_NODE"
    | "VAEL_HTML_INVALID_SELECTOR"
    | "VAEL_HTML_INVALID_URL"
    | "VAEL_HTML_INVALID_OPTION"
    | "VAEL_HTML_INVALID_ATTRIBUTE"
    | "VAEL_HTML_TOO_LARGE"
    | "VAEL_HTML_TOO_MANY_DOCUMENTS"
    | "VAEL_HTML_LIMIT_EXCEEDED";

  /**
   * Typed error thrown by `vael:html` parsing, selector, and DOM operations,
   * carrying a stable `VAEL_HTML_*` error code.
   *
   * @since 0.0.0-alpha.8
   */
  export class HtmlError extends Error {
    /**
     * Error name (`"HtmlError"`).
     *
     * @since 0.0.0-alpha.8
     */
    override readonly name: "HtmlError";

    /**
     * Machine-readable `VAEL_HTML_*` error classification.
     *
     * @since 0.0.0-alpha.8
     */
    readonly code: HtmlErrorCode;

    /**
     * Construct an `HtmlError`.
     *
     * @param code Machine-readable `HtmlErrorCode`.
     * @param message Human-readable error message.
     * @example
     * ```ts
     * import { HtmlError } from "vael:html";
     *
     * const err = new HtmlError("VAEL_HTML_INVALID_SELECTOR", "unexpected token");
     * console.log(err.name, err.code); // "HtmlError" "VAEL_HTML_INVALID_SELECTOR"
     * ```
     * @since 0.0.0-alpha.8
     */
    constructor(code: HtmlErrorCode, message: string);
  }

  /**
   * Options accepted by `parse()` and `parseFragment()`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ParseOptions {
    /**
     * Optional absolute base URL used for `baseURI` and `resolveUrl()`.
     * Must be a valid absolute URL when provided.
     *
     * @since 0.0.0-alpha.8
     */
    baseUrl?: string;

    /**
     * Maximum HTML input size in bytes (default `16 MiB`, hard ceiling
     * `64 MiB`). Inputs exceeding this limit throw `HtmlError` with code
     * `"VAEL_HTML_TOO_LARGE"`.
     *
     * @since 0.0.0-alpha.8
     */
    maxBytes?: number;
    /** Maximum retained nodes (default `1_000_000`). @since 0.0.0-alpha.20 */
    maxNodes?: number;
    /** Maximum nesting depth, including `<template>` contents (default `4096`). @since 0.0.0-alpha.20 */
    maxDepth?: number;
    /** Maximum materialized query or child-list results. @since 0.0.0-alpha.20 */
    maxQueryResults?: number;
  }

  /**
   * Live token-list view over an element's `class` attribute.
   *
   * Operations on a `ClassList` whose owning `HtmlDocument` has been disposed
   * throw `HtmlError` with code `"VAEL_HTML_DISPOSED"`.
   *
   * @since 0.0.0-alpha.8
   */
  export class ClassList {
    /**
     * Cannot be constructed directly; access via `HtmlElement.classList`.
     *
     * @since 0.0.0-alpha.8
     */
    private constructor();

    /**
     * Number of unique class tokens currently on the element.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card active"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.classList.length); // 2
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly length: number;

    /**
     * Raw `class` attribute string.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card active"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.classList.value); // "card active"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly value: string;

    /**
     * Return `true` if `token` is present in the element's class list.
     *
     * @param token Single class token (no whitespace).
     * @returns `true` when `token` is present.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card active"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.classList.contains("active")); // true
     * ```
     * @since 0.0.0-alpha.8
     */
    contains(token: string): boolean;

    /**
     * Add one or more class tokens to the element if not already present.
     *
     * @param tokens Non-empty class tokens without ASCII whitespace.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_OPTION"` on empty or whitespace tokens,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card"></div>');
     * const el = doc.querySelector("div")!;
     * el.classList.add("active", "highlighted");
     * console.log(el.className); // "card active highlighted"
     * ```
     * @since 0.0.0-alpha.8
     */
    add(...tokens: string[]): void;

    /**
     * Remove one or more class tokens from the element.
     *
     * @param tokens Non-empty class tokens without ASCII whitespace.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_OPTION"` on empty or whitespace tokens,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card active"></div>');
     * const el = doc.querySelector("div")!;
     * el.classList.remove("active");
     * console.log(el.className); // "card"
     * ```
     * @since 0.0.0-alpha.8
     */
    remove(...tokens: string[]): void;

    /**
     * Toggle `token` on the element (or force presence when `force` is given).
     *
     * @param token Class token to toggle.
     * @param force Optional boolean forcing add (`true`) or remove (`false`).
     * @returns `true` if `token` is present after the operation.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_OPTION"` if `token` is empty or contains ASCII whitespace,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.classList.toggle("active")); // true
     * console.log(el.classList.toggle("active")); // false
     * ```
     * @since 0.0.0-alpha.8
     */
    toggle(token: string, force?: boolean): boolean;

    /**
     * Replace `oldToken` with `newToken` in place if `oldToken` is present.
     *
     * @param oldToken Existing class token to replace.
     * @param newToken Replacement class token.
     * @returns `true` if `oldToken` existed and was replaced.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_OPTION"` if `oldToken` or `newToken` is empty or contains ASCII whitespace,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="btn btn-old"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.classList.replace("btn-old", "btn-new")); // true
     * console.log(el.className); // "btn btn-new"
     * ```
     * @since 0.0.0-alpha.8
     */
    replace(oldToken: string, newToken: string): boolean;

    /**
     * Return the class token at zero-based `index`, or `null` if out of bounds.
     *
     * @param index Zero-based token index.
     * @returns Token string or `null`.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card primary"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.classList.item(1)); // "primary"
     * ```
     * @since 0.0.0-alpha.8
     */
    item(index: number): string | null;

    /**
     * Return all unique class tokens in order as a plain array.
     *
     * @returns Array of class token strings.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="a b a"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.classList.toArray()); // ["a", "b"]
     * ```
     * @since 0.0.0-alpha.8
     */
    toArray(): string[];

    /**
     * Serialize the normalized class list as a space-delimited string.
     *
     * @returns Space-separated class tokens.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="a b"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.classList.toString()); // "a b"
     * ```
     * @since 0.0.0-alpha.8
     */
    toString(): string;

    /**
     * Iterate over unique class tokens in order.
     *
     * @returns Iterator yielding each class token string.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="a b"></div>');
     * const el = doc.querySelector("div")!;
     * console.log([...el.classList]); // ["a", "b"]
     * ```
     * @since 0.0.0-alpha.8
     */
    [Symbol.iterator](): IterableIterator<string>;
  }

  /**
   * Element handle belonging to an open `HtmlDocument`.
   *
   * Operations on elements whose owning `HtmlDocument` has been disposed throw
   * `HtmlError` with code `"VAEL_HTML_DISPOSED"`.
   *
   * @since 0.0.0-alpha.8
   */
  export class HtmlElement {
    /**
     * Cannot be constructed directly; obtain handles via `HtmlDocument` or
     * `HtmlElement` traversal and query methods.
     *
     * @since 0.0.0-alpha.8
     */
    private constructor();

    /**
     * Element tag name in ASCII uppercase for HTML elements (e.g. `"DIV"`, `"A"`).
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<a href="/home">Home</a>');
     * console.log(doc.querySelector("a")!.tagName); // "A"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly tagName: string;

    /**
     * Element local name in lowercase for HTML elements (e.g. `"div"`, `"a"`).
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<a href="/home">Home</a>');
     * console.log(doc.querySelector("a")!.localName); // "a"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly localName: string;

    /**
     * Value of the `id` attribute (`""` when absent).
     *
     * @throws {HtmlError} with `"VAEL_HTML_TOO_LARGE"` if the attribute exceeds the mutation budget, or `"VAEL_HTML_DISPOSED"` if the owning doc was disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<section id="hero"></section>');
     * const el = doc.querySelector("section")!;
     * console.log(el.id); // "hero"
     * el.id = "banner";
     * ```
     * @since 0.0.0-alpha.8
     */
    id: string;

    /**
     * Raw `class` attribute string (`""` when absent).
     *
     * @throws {HtmlError} with `"VAEL_HTML_TOO_LARGE"` if the class attribute exceeds the mutation budget, or `"VAEL_HTML_DISPOSED"` if the owning doc was disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card"></div>');
     * const el = doc.querySelector("div")!;
     * console.log(el.className); // "card"
     * el.className = "card featured";
     * ```
     * @since 0.0.0-alpha.8
     */
    className: string;

    /**
     * Live `ClassList` helper for inspecting and mutating classes.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card"></div>');
     * const el = doc.querySelector("div")!;
     * el.classList.add("open");
     * console.log(el.classList.contains("open")); // true
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly classList: ClassList;

    /**
     * Read-only snapshot object mapping camelCase keys derived from `data-*`
     * attributes (`data-foo-bar` -> `fooBar`) to their string values.
     *
     * Because `dataset` returns a read-only snapshot, assigning properties on
     * it does not mutate the element; use `setAttribute("data-...", ...)` or
     * `removeAttribute("data-...")` to modify `data-*` attributes.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<tr data-version-tag="v0.4.2"></tr>');
     * const row = doc.querySelector("tr")!;
     * console.log(row.dataset.versionTag); // "v0.4.2"
     * row.setAttribute("data-version-tag", "v0.4.3");
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly dataset: Readonly<Record<string, string>>;

    /**
     * Concatenated text content of this element and all descendants.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<td>0.4.2 <span>latest</span></td>');
     * console.log(doc.querySelector("td")!.textContent); // "0.4.2 latest"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly textContent: string;

    /**
     * Concatenated text of direct text child nodes only (excluding descendant
     * elements' text).
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<td>0.4.2 <span>latest</span></td>');
     * console.log(doc.querySelector("td")!.ownText.trim()); // "0.4.2"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly ownText: string;

    /**
     * Serialized HTML of this element's children.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div><span>hi</span></div>');
     * console.log(doc.querySelector("div")!.innerHTML); // "<span>hi</span>"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly innerHTML: string;

    /**
     * Serialized HTML of this element including its own start and end tags.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div><span>hi</span></div>');
     * console.log(doc.querySelector("div")!.outerHTML); // "<div><span>hi</span></div>"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly outerHTML: string;

    /**
     * Parent element, or `null` when this node is at the root or detached.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<section><p>hi</p></section>');
     * console.log(doc.querySelector("p")!.parentElement?.tagName); // "SECTION"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly parentElement: HtmlElement | null;

    /**
     * Direct child elements in tree order as a plain array.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<ul><li>1</li><li>2</li></ul>');
     * console.log(doc.querySelector("ul")!.children.length); // 2
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly children: HtmlElement[];

    /**
     * First direct child element, or `null` if none.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<ul><li>1</li><li>2</li></ul>');
     * console.log(doc.querySelector("ul")!.firstElementChild?.textContent); // "1"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly firstElementChild: HtmlElement | null;

    /**
     * Last direct child element, or `null` if none.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<ul><li>1</li><li>2</li></ul>');
     * console.log(doc.querySelector("ul")!.lastElementChild?.textContent); // "2"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly lastElementChild: HtmlElement | null;

    /**
     * Immediately following sibling element, or `null` if none.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<ul><li class="a">1</li><li>2</li></ul>');
     * console.log(doc.querySelector("li.a")!.nextElementSibling?.textContent); // "2"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly nextElementSibling: HtmlElement | null;

    /**
     * Immediately preceding sibling element, or `null` if none.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<ul><li>1</li><li class="b">2</li></ul>');
     * console.log(doc.querySelector("li.b")!.previousElementSibling?.textContent); // "1"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly previousElementSibling: HtmlElement | null;

    /**
     * Return the value of attribute `name`, or `null` if absent.
     *
     * @param name Attribute name (case-insensitive on HTML elements).
     * @returns Attribute value or `null`.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<a href="/about">About</a>');
     * console.log(doc.querySelector("a")!.getAttribute("href")); // "/about"
     * ```
     * @since 0.0.0-alpha.8
     */
    getAttribute(name: string): string | null;

    /**
     * Set attribute `name` to `value`.
     *
     * @param name Valid HTML attribute name.
     * @param value Attribute value string.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_ATTRIBUTE"` if `name` is invalid,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<a>Link</a>');
     * const a = doc.querySelector("a")!;
     * a.setAttribute("href", "https://vaeljs.com");
     * console.log(a.getAttribute("href")); // "https://vaeljs.com"
     * ```
     * @since 0.0.0-alpha.8
     */
    setAttribute(name: string, value: string): void;

    /**
     * Remove attribute `name` from this element if present.
     *
     * @param name Attribute name to remove.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<button disabled>Go</button>');
     * const btn = doc.querySelector("button")!;
     * btn.removeAttribute("disabled");
     * console.log(btn.hasAttribute("disabled")); // false
     * ```
     * @since 0.0.0-alpha.8
     */
    removeAttribute(name: string): void;

    /**
     * Return `true` if attribute `name` exists on this element.
     *
     * @param name Attribute name to check.
     * @returns `true` when present.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<input type="text" required>');
     * console.log(doc.querySelector("input")!.hasAttribute("required")); // true
     * ```
     * @since 0.0.0-alpha.8
     */
    hasAttribute(name: string): boolean;

    /**
     * Return all attribute names on this element in attribute order.
     *
     * @returns Array of attribute names.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<a id="top" href="#top">Top</a>');
     * console.log(doc.querySelector("a")!.getAttributeNames()); // ["id", "href"]
     * ```
     * @since 0.0.0-alpha.8
     */
    getAttributeNames(): string[];

    /**
     * Resolve the URL in attribute `attr` (default `"href"`) against the
     * owning `HtmlDocument`'s effective `baseURI` (`<base href>` resolved over
     * `ParseOptions.baseUrl`). Returns `null` if the attribute is absent or
     * relative without a base URL.
     *
     * @param attr Attribute name containing a URL (defaults to `"href"`).
     * @returns Resolved absolute URL string, or `null`.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<img src="logo.png">', {
     *   baseUrl: "https://example.com/assets/",
     * });
     * console.log(doc.querySelector("img")!.resolveUrl("src")); // "https://example.com/assets/logo.png"
     * ```
     * @since 0.0.0-alpha.8
     */
    resolveUrl(attr?: string): string | null;

    /**
     * Return the first descendant element matching CSS `selector`, or `null`.
     *
     * @param selector CSS selector string.
     * @returns First matching descendant `HtmlElement` or `null`.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_SELECTOR"` on invalid selector syntax,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card"><a href="/x">Go</a></div>');
     * const card = doc.querySelector("div.card")!;
     * console.log(card.querySelector("a")?.getAttribute("href")); // "/x"
     * ```
     * @since 0.0.0-alpha.8
     */
    querySelector(selector: string): HtmlElement | null;

    /**
     * Return all descendant elements matching CSS `selector` in tree order.
     *
     * @param selector CSS selector string.
     * @returns Plain array of matching `HtmlElement` objects.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_SELECTOR"` on invalid selector syntax,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<ul><li>a</li><li>b</li></ul>');
     * const ul = doc.querySelector("ul")!;
     * console.log(ul.querySelectorAll("li").map((li) => li.textContent)); // ["a", "b"]
     * ```
     * @since 0.0.0-alpha.8
     */
    querySelectorAll(selector: string): HtmlElement[];

    /**
     * Return all descendant elements with matching tag name (`"*"` matches all).
     *
     * @param tagName Tag name (ASCII case-insensitive for HTML elements).
     * @returns Plain array of matching `HtmlElement` objects.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div><span>1</span><span>2</span></div>');
     * const div = doc.querySelector("div")!;
     * console.log(div.getElementsByTagName("span").length); // 2
     * ```
     * @since 0.0.0-alpha.8
     */
    getElementsByTagName(tagName: string): HtmlElement[];

    /**
     * Return all descendant elements possessing all whitespace-separated
     * class tokens in `classNames`.
     *
     * @param classNames Space-separated class names.
     * @returns Plain array of matching `HtmlElement` objects.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div><p class="item active">1</p><p class="item">2</p></div>');
     * const div = doc.querySelector("div")!;
     * console.log(div.getElementsByClassName("item active").length); // 1
     * ```
     * @since 0.0.0-alpha.8
     */
    getElementsByClassName(classNames: string): HtmlElement[];

    /**
     * Walk up from this element (inclusive) and return the closest ancestor
     * matching CSS `selector`, or `null` if none matches.
     *
     * @param selector CSS selector string.
     * @returns Closest matching `HtmlElement` or `null`.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_SELECTOR"` on invalid selector syntax,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<table><tr data-id="7"><td><a href="#">edit</a></td></tr></table>');
     * const link = doc.querySelector("a")!;
     * console.log(link.closest("tr")?.dataset.id); // "7"
     * ```
     * @since 0.0.0-alpha.8
     */
    closest(selector: string): HtmlElement | null;

    /**
     * Return `true` if this element matches CSS `selector`.
     *
     * @param selector CSS selector string.
     * @returns `true` if the element matches.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_SELECTOR"` on invalid selector syntax,
     * or `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<a class="btn primary" href="/go">Go</a>');
     * console.log(doc.querySelector("a")!.matches("a.btn[href]")); // true
     * ```
     * @since 0.0.0-alpha.8
     */
    matches(selector: string): boolean;

    /**
     * Return `true` when `other` is an `HtmlElement` wrapper for the same native
     * node in the same parsed doc. Repeated lookups of the same node may return
     * distinct wrapper objects (`el !== doc.querySelector("div")`), so use this
     * method for DOM-style node identity checks.
     *
     * @param other Candidate value (non-elements return `false`).
     * @returns `true` when both wrappers address the same doc and node.
     * @throws {TypeError} on wrong argument count or forged receiver.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning doc was disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div id="a"></div>');
     * const one = doc.getElementById("a");
     * const two = doc.querySelector("div");
     * console.log(one !== two, one!.isSameNode(two)); // true true
     * ```
     * @since 0.0.0-alpha.15
     */
    isSameNode(other: unknown): boolean;

    /**
     * Detach this element from its parent in the DOM tree.
     *
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if the owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div><span class="ad">ad</span><p>keep</p></div>');
     * doc.querySelector("span.ad")?.remove();
     * console.log(doc.querySelector("div")!.innerHTML); // "<p>keep</p>"
     * ```
     * @since 0.0.0-alpha.8
     */
    remove(): void;

    /**
     * Replace this element with nodes parsed from the HTML fragment `html`.
     *
     * @param html Replacement HTML fragment string.
     * @throws {HtmlError} with `"VAEL_HTML_TOO_LARGE"` if `html` or cumulative mutated bytes
     * exceed the owning `HtmlDocument`'s byte budget, or `"VAEL_HTML_DISPOSED"` if the
     * owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div><em>old</em></div>');
     * doc.querySelector("em")!.replaceWith("<strong>new</strong>");
     * console.log(doc.querySelector("div")!.innerHTML); // "<strong>new</strong>"
     * ```
     * @since 0.0.0-alpha.8
     */
    replaceWith(html: string): void;

    /**
     * Parse `html` as a fragment and append its nodes as the last children of
     * this element.
     *
     * @param html HTML fragment string to append.
     * @throws {HtmlError} with `"VAEL_HTML_TOO_LARGE"` if `html` or cumulative mutated bytes
     * exceed the owning `HtmlDocument`'s byte budget, or `"VAEL_HTML_DISPOSED"` if the
     * owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<ul><li>1</li></ul>');
     * doc.querySelector("ul")!.append("<li>2</li>");
     * console.log(doc.querySelector("ul")!.innerHTML); // "<li>1</li><li>2</li>"
     * ```
     * @since 0.0.0-alpha.8
     */
    append(html: string): void;
    /**
     * Append text without parsing it as HTML. Empty text is a no-op.
     * @param text Text to append.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     * const doc = parse("<div id=\"d\"></div>");
     * doc.getElementById("d").appendText("hi");
     * doc.dispose();
     * ```
     * @since 0.0.0-alpha.20
     */
    appendText(text: string): void;
    /**
     * Prepend text without parsing it as HTML. Empty text is a no-op.
     * @param text Text to prepend.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     * const doc = parse("<div id=\"d\">tail</div>");
     * doc.getElementById("d").prependText("hi");
     * doc.dispose();
     * ```
     * @since 0.0.0-alpha.20
     */
    prependText(text: string): void;
    /**
     * Replace text content. Empty text clears the node without adding an empty text node.
     * @param text Replacement text.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     * const doc = parse("<div id=\"d\">old</div>");
     * doc.getElementById("d").setTextContent("new");
     * doc.dispose();
     * ```
     * @since 0.0.0-alpha.20
     */
    setTextContent(text: string): void;
    /**
     * Resolve a URL and return it only for http, https, mailto, or tel.
     * @param value Optional URL or path to resolve against the base URL.
     * @returns The safe URL, or null.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     * const doc = parse("<a id=\"a\" href=\"https://example.test\"></a>");
     * doc.getElementById("a").resolveSafeUrl();
     * doc.dispose();
     * ```
     * @since 0.0.0-alpha.20
     */
    resolveSafeUrl(value?: string): string | null;

    /**
     * Parse `html` as a fragment and prepend its nodes as the first children of
     * this element.
     *
     * @param html HTML fragment string to prepend.
     * @throws {HtmlError} with `"VAEL_HTML_TOO_LARGE"` if `html` or cumulative mutated bytes
     * exceed the owning `HtmlDocument`'s byte budget, or `"VAEL_HTML_DISPOSED"` if the
     * owning `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<ul><li>2</li></ul>');
     * doc.querySelector("ul")!.prepend("<li>1</li>");
     * console.log(doc.querySelector("ul")!.innerHTML); // "<li>1</li><li>2</li>"
     * ```
     * @since 0.0.0-alpha.8
     */
    prepend(html: string): void;
  }

  /**
   * Parsed HTML5 DOM tree or fragment backed by an engine-managed native DOM
   * store. Supports deterministic disposal via `dispose()` and
   * `using doc = parse(...)` (`[Symbol.dispose]()`).
   *
   * @since 0.0.0-alpha.8
   */
  export class HtmlDocument {
    /**
     * Cannot be constructed directly; create via `parse()` or `parseFragment()`.
     *
     * @since 0.0.0-alpha.8
     */
    private constructor();

    /**
     * Document title (`<title>` text with collapsed ASCII whitespace), or `""`.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<head><title>VaelJS Docs</title></head>');
     * console.log(doc.title); // "VaelJS Docs"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly title: string;

    /**
     * The `<head>` element, or `null` if absent (e.g. on fragments).
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<head><meta charset="utf-8"></head><body></body>');
     * console.log(doc.head?.tagName); // "HEAD"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly head: HtmlElement | null;

    /**
     * The `<body>` element, or `null` if absent (e.g. on fragments).
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<body><p>Hello</p></body>');
     * console.log(doc.body?.tagName); // "BODY"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly body: HtmlElement | null;

    /**
     * Root `<html>` element of a full HTML tree, or `null` for fragments.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<html lang="en"><body></body></html>');
     * console.log(doc.documentElement?.getAttribute("lang")); // "en"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly documentElement: HtmlElement | null;

    /**
     * Effective `baseURI` respecting `<base href>` resolved against
     * `ParseOptions.baseUrl`, or `null` when unavailable.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<base href="/v2/">', { baseUrl: "https://example.com/docs/" });
     * console.log(doc.baseURI); // "https://example.com/v2/"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly baseURI: string | null;

    /**
     * Serialized HTML of the full page or fragment contents.
     *
     * @example
     * ```ts
     * import { parseFragment } from "vael:html";
     *
     * using frag = parseFragment('<p>hello</p>');
     * console.log(frag.outerHTML); // "<p>hello</p>"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly outerHTML: string;

    /**
     * Concatenated text content of the parsed HTML or fragment.
     *
     * @example
     * ```ts
     * import { parseFragment } from "vael:html";
     *
     * using frag = parseFragment('<p>hello </p><span>world</span>');
     * console.log(frag.textContent); // "hello world"
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly textContent: string;

    /**
     * Whether this `HtmlDocument` handle has already been disposed.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * const doc = parse('<p>hi</p>');
     * console.log(doc.disposed); // false
     * doc.dispose();
     * console.log(doc.disposed); // true
     * ```
     * @since 0.0.0-alpha.8
     */
    readonly disposed: boolean;

    /**
     * Return the first element in tree order matching CSS `selector`, or
     * `null` if none matches.
     *
     * @param selector CSS selector string.
     * @returns First matching `HtmlElement` or `null`.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_SELECTOR"` on invalid selector syntax,
     * or `"VAEL_HTML_DISPOSED"` if this `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<main><h1 class="title">Hello</h1></main>');
     * console.log(doc.querySelector("h1.title")?.textContent); // "Hello"
     * ```
     * @since 0.0.0-alpha.8
     */
    querySelector(selector: string): HtmlElement | null;

    /**
     * Return all elements matching CSS `selector` in tree order as a plain
     * array.
     *
     * @param selector CSS selector string.
     * @returns Plain array of matching `HtmlElement` objects.
     * @throws {HtmlError} with `"VAEL_HTML_INVALID_SELECTOR"` on invalid selector syntax,
     * or `"VAEL_HTML_DISPOSED"` if this `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<a href="/a">A</a><a href="/b">B</a>');
     * console.log(doc.querySelectorAll("a").length); // 2
     * ```
     * @since 0.0.0-alpha.8
     */
    querySelectorAll(selector: string): HtmlElement[];

    /**
     * Return the first element whose `id` attribute equals `id`, or `null`.
     *
     * @param id Exact element ID string.
     * @returns Matching `HtmlElement` or `null`.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if this `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div id="app">ready</div>');
     * console.log(doc.getElementById("app")?.textContent); // "ready"
     * ```
     * @since 0.0.0-alpha.8
     */
    getElementById(id: string): HtmlElement | null;

    /**
     * Return all elements matching `tagName` (`"*"` matches every element).
     *
     * @param tagName Tag name (ASCII case-insensitive for HTML elements).
     * @returns Plain array of matching `HtmlElement` objects.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if this `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<p>one</p><p>two</p>');
     * console.log(doc.getElementsByTagName("p").length); // 2
     * ```
     * @since 0.0.0-alpha.8
     */
    getElementsByTagName(tagName: string): HtmlElement[];

    /**
     * Return all elements possessing every whitespace-separated class token in
     * `classNames`.
     *
     * @param classNames Space-separated class names.
     * @returns Plain array of matching `HtmlElement` objects.
     * @throws {HtmlError} with `"VAEL_HTML_DISPOSED"` if this `HtmlDocument` has been disposed.
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * using doc = parse('<div class="card active"></div><div class="card"></div>');
     * console.log(doc.getElementsByClassName("card active").length); // 1
     * ```
     * @since 0.0.0-alpha.8
     */
    getElementsByClassName(classNames: string): HtmlElement[];

    /**
     * Release the native DOM arena associated with this `HtmlDocument`. Idempotent;
     * `dispose()` itself may be called repeatedly and `doc.disposed` returns `true`
     * after disposal, while other operations on the `HtmlDocument` or its elements
     * throw `HtmlError` with code `"VAEL_HTML_DISPOSED"`.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * const doc = parse('<p>hi</p>');
     * doc.dispose();
     * doc.dispose(); // safe no-op
     * ```
     * @since 0.0.0-alpha.8
     */
    dispose(): void;

    /**
     * Alias of `dispose()` enabling deterministic cleanup with `using doc = parse(...)`.
     *
     * @example
     * ```ts
     * import { parse } from "vael:html";
     *
     * {
     *   using doc = parse('<p>scoped</p>');
     *   console.log(doc.querySelector("p")?.textContent);
     * }
     * ```
     * @since 0.0.0-alpha.8
     */
    [Symbol.dispose](): void;
  }

  /**
   * Parse a full HTML5 source string into a disposable `HtmlDocument`.
   *
   * @param html HTML5 source string.
   * @param options Optional `baseUrl` and `maxBytes` limits.
   * @returns Parsed `HtmlDocument`.
   * @throws {HtmlError} on oversized input (`"VAEL_HTML_TOO_LARGE"`), invalid
   * `baseUrl` (`"VAEL_HTML_INVALID_URL"`), invalid `maxBytes`
   * (`"VAEL_HTML_INVALID_OPTION"`), or open-handle limit
   * (`"VAEL_HTML_TOO_MANY_DOCUMENTS"`).
   * @example
   * ```ts
   * import { parse } from "vael:html";
   *
   * using doc = parse('<!DOCTYPE html><html><body><h1>Hi</h1></body></html>');
   * console.log(doc.querySelector("h1")?.textContent); // "Hi"
   * ```
   * @since 0.0.0-alpha.8
   */
  export function parse(html: string, options?: ParseOptions): HtmlDocument;

  /**
   * Parse an HTML5 fragment string (in a `<body>` context) into a disposable
   * `HtmlDocument`.
   *
   * Internally, the HTML5 fragment parser attaches top-level fragment nodes
   * beneath a synthetic `<html>` wrapper element. That wrapper is hidden from
   * `documentElement`, `head`, `body`, `parentElement`, `closest()`,
   * `outerHTML`, and `querySelector("html")` so fragment roots behave as
   * top-level siblings, though descendant selectors targeting `html` against
   * the underlying DOM tree may still match ancestors.
   *
   * @param html HTML5 fragment source string.
   * @param options Optional `baseUrl` and `maxBytes` limits.
   * @returns Parsed `HtmlDocument` representing the fragment.
   * @throws {HtmlError} on oversized input (`"VAEL_HTML_TOO_LARGE"`), invalid
   * `baseUrl` (`"VAEL_HTML_INVALID_URL"`), invalid `maxBytes`
   * (`"VAEL_HTML_INVALID_OPTION"`), or open-handle limit
   * (`"VAEL_HTML_TOO_MANY_DOCUMENTS"`).
   * @example
   * ```ts
   * import { parseFragment } from "vael:html";
   *
   * using frag = parseFragment('<li class="row">v0.4.2</li><li class="row">v0.4.1</li>');
   * console.log(frag.querySelectorAll("li.row").length); // 2
   * ```
   * @since 0.0.0-alpha.8
   */
  export function parseFragment(html: string, options?: ParseOptions): HtmlDocument;
}
