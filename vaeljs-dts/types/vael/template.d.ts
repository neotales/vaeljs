/**
 * Go `text/template` engine with Sprig helpers, template sets, and HTML escaping.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Supports one-shot rendering, pre-compiled `Template` objects, multi-template
 * `TemplateSet` layouts (`define`/`block`/`template`), bounded execution
 * limits, and optional automatic HTML escaping.
 *
 * @remarks
 * **Template-language contract.** Sources use Go `text/template` syntax
 * (`{{ .path }}`, `if`/`else`/`with`/`range`, pipelines, variables,
 * `define`/`block`/`template`, and `len`/`index`). Limits are bounded: source
 * length (default 1 MiB, ceiling 16 MiB on native), control nesting depth
 * (default 100, hard ceiling 128), output length (default 4 MiB, ceiling
 * 16 MiB), loop iterations and helper calls (default 100 000, ceiling 1 000 000
 * each). JSON data is limited to 128 nesting depth, 100 000 nodes, and 8 MiB
 * cumulative string bytes on native runtimes (1 MiB in `virtual-fs`/`wasm32`).
 *
 * Helpers include Go builtins plus the deterministic Sprig subset (unless
 * `sprig: false`; `hermetic: true` omits clock helpers). Templating is hermetic
 * with respect to the host environment: `env` and `expandenv` are
 * intentionally not registered. `escapeHtml`/`htmlEscape` escape HTML text;
 * `safeHtml` marks trusted markup for HTML text and quoted normal attributes
 * only, while `safeUrl`, `safeJs`, and `safeCss` are explicit per-context
 * opt-ins. `{{template}}`/`{{define}}`/`{{block}}` partials must end in HTML
 * text context when `htmlEscape` is enabled.
 *
 * `htmlEscape` defaults to `false`: rendering is plain text by default and is
 * **not** an XSS-safe default. Pass `htmlEscape: true` (or escape with
 * `escapeHtml`) whenever output is emitted into an HTML page.
 *
 * @example
 * ```ts
 * import { createTemplateSet, render } from "vael:template";
 *
 * console.log(render("Hello, {{ upper .name }}!", { name: "vael" }));
 *
 * const set = createTemplateSet({ htmlEscape: true })
 *   .add("layout", "<html><body>{{ block \"content\" . }}{{ end }}</body></html>")
 *   .add("page", "{{ template \"layout\" . }}{{ define \"content\" }}<p>{{ .msg }}</p>{{ end }}");
 * console.log(set.render("page", { msg: "<safe>" }));
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:template" {
  /**
   * Error codes reported on `Error.code` by `vael:template` operations.
   *
   * @since 0.0.0-alpha.0
   */
  export type TemplateErrorCode =
    | "PARSE"
    | "RENDER"
    | "LIMIT_EXCEEDED"
    | "TEMPLATE_NOT_FOUND"
    | "INVALID_NAME"
    | "INVALID_DATA";

  /**
   * Options controlling Sprig helpers, HTML auto-escaping, and safety bounds.
   *
   * @since 0.0.0-alpha.0
   */
  export interface TemplateOptions {
    /** Enable safe deterministic Sprig template helpers (default: `true`). @since 0.0.0-alpha.0 */
    sprig?: boolean;
    /**
     * How a missing final field is treated. `"null"` (default) evaluates it as
     * nil so `if`/`with` can guard it. `"error"` fails the render. Explicit
     * `undefined` is the same as omitting the option.
     * @since 0.0.0-alpha.20
     */
    missingValue?: "error" | "null";

    /**
     * Restrict Sprig helpers to hermetic functions, omitting clock- and
     * environment-reading helpers such as `now` and `ago` (default: `false`).
     *
     * @since 0.0.0-alpha.0
     */
    hermetic?: boolean;

    /**
     * Automatically HTML-escape interpolated values unless marked with
     * `safeHtml` (default: `false` — plain text mode, **not HTML-safe**).
     * Set `true` for any output rendered into HTML.
     *
     * @since 0.0.0-alpha.0
     */
    htmlEscape?: boolean;

    /** Missing final-field behavior: `"null"` renders Go's `<no value>` (default), `"error"` fails with `RENDER`. @since 0.0.0-alpha.15 */
    missingValue?: "error" | "null";

    /** Maximum template source length in UTF-8 bytes (default: `1_048_576`, hard max `16_777_216`). @since 0.0.0-alpha.0 */
    maxSourceLength?: number;

    /** Maximum control-structure nesting depth (default: `100`, hard max `128`). @since 0.0.0-alpha.0 */
    maxNestingDepth?: number;

    /** Maximum rendered output length in UTF-8 bytes (default: `4_194_304`, hard max `16_777_216`). @since 0.0.0-alpha.0 */
    maxOutputLength?: number;

    /** Maximum `range` loop iterations per render (default: `100_000`, hard max `1_000_000`). @since 0.0.0-alpha.0 */
    maxIterations?: number;

    /** Maximum helper function calls per render (default: `100_000`, hard max `1_000_000`). @since 0.0.0-alpha.0 */
    maxFunctionCalls?: number;
  }

  /**
   * A pre-compiled Go `text/template` ready for repeated rendering.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Template {
    /**
     * Render the compiled template against an optional JSON data object.
     *
     * @param data Optional JSON object context (defaults to `{}`).
     * @returns Rendered template output string.
     * @throws {Error} with `code: TemplateErrorCode`.
     * @example
     * ```ts
     * import { compile } from "vael:template";
     *
     * const tpl = compile("Hi {{ .user }}");
     * console.log(tpl.render({ user: "Ada" }));
     * ```
     * @example
     * ```ts
     * import { compile } from "vael:template";
     *
     * const tpl = compile("<p>{{ .bio }}</p>", { htmlEscape: true });
     * console.log(tpl.render({ bio: "<script>" })); // "<p>&lt;script&gt;</p>"
     * ```
     * @since 0.0.0-alpha.0
     */
    render(data?: { readonly [key: string]: unknown }): string;
  }

  /**
   * A named collection of templates supporting `define`, `template`, and
   * `block` layouts and partials.
   *
   * @since 0.0.0-alpha.0
   */
  export interface TemplateSet {
    /**
     * Validate and register a named template in the set, replacing any existing
     * entry with the same name. Returns `this` for chaining.
     *
     * @param name Unique template name.
     * @param source Go `text/template` source text.
     * @returns `this` for chaining.
     * @throws {Error} with `code` `"INVALID_NAME"`, `"INVALID_DATA"`,
     * `"LIMIT_EXCEEDED"`, or `"PARSE"`.
     * @example
     * ```ts
     * import { createTemplateSet } from "vael:template";
     *
     * const set = createTemplateSet()
     *   .add("header", "=== {{ .title }} ===")
     *   .add("doc", "{{ template \"header\" . }}\n{{ .body }}");
     * console.log(set.names()); // ["doc", "header"]
     * ```
     * @since 0.0.0-alpha.0
     */
    add(name: string, source: string): TemplateSet;

    /**
     * Render the registered template `name` against optional JSON object `data`.
     *
     * @param name Registered template name to execute.
     * @param data Optional JSON object context (defaults to `{}`).
     * @returns Rendered template output string.
     * @throws {Error} with `code` `"TEMPLATE_NOT_FOUND"`, `"INVALID_NAME"`,
     * `"INVALID_DATA"`, `"LIMIT_EXCEEDED"`, `"PARSE"`, or `"RENDER"`.
     * @example
     * ```ts
     * import { createTemplateSet } from "vael:template";
     *
     * const set = createTemplateSet()
     *   .add("greet", "Hello, {{ .name }}!");
     * console.log(set.render("greet", { name: "Ada" }));
     * ```
     * @example
     * ```ts
     * import { createTemplateSet } from "vael:template";
     *
     * const set = createTemplateSet({ htmlEscape: true })
     *   .add("layout", "<div>{{ block \"body\" . }}{{ end }}</div>")
     *   .add("page", "{{ template \"layout\" . }}{{ define \"body\" }}{{ .msg }}{{ end }}");
     * console.log(set.render("page", { msg: "<b>ok</b>" }));
     * ```
     * @since 0.0.0-alpha.0
     */
    render(name: string, data?: { readonly [key: string]: unknown }): string;

    /**
     * Return the registered template names in sorted order.
     *
     * @returns Lexicographically sorted list of registered template names.
     * @example
     * ```ts
     * import { createTemplateSet } from "vael:template";
     *
     * const set = createTemplateSet().add("z", "1").add("a", "2");
     * console.log(set.names()); // ["a", "z"]
     * ```
     * @since 0.0.0-alpha.0
     */
    names(): string[];
  }

  /**
   * Compile and render a Go `text/template` once against optional JSON object
   * `data`.
   *
   * @remarks Plain-text by default: `htmlEscape` defaults to `false`, so the
   * output is **not HTML-safe** unless `options.htmlEscape` is `true`.
   * @param source Go `text/template` source text.
   * @param data Optional JSON object context (defaults to `{}`).
   * @param options Optional Sprig, HTML-escaping, and resource limit options.
   * @returns Rendered template output string.
   * @throws {TypeError} on wrong argument types.
   * @throws {Error} with `code: TemplateErrorCode`.
   * @example
   * ```ts
   * import { render } from "vael:template";
   *
   * console.log(render("Items: {{ len .items }}", { items: [1, 2, 3] }));
   * ```
   * @example
   * ```ts
   * import { render } from "vael:template";
   *
   * const html = render("<p>{{ .text }}</p>", { text: "<ok>" }, {
   *   htmlEscape: true,
   *   hermetic: true,
   * });
   * console.log(html); // "<p>&lt;ok&gt;</p>"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function render(
    source: string,
    data?: { readonly [key: string]: unknown },
    options?: TemplateOptions,
  ): string;

  /**
   * Compile a Go `text/template` once for repeated rendering.
   *
   * @remarks Plain-text by default: pass `{ htmlEscape: true }` if rendered
   * output is placed into HTML; `safeHtml` alone does not escape URLs/JS/CSS.
   * @param source Go `text/template` source text.
   * @param options Optional Sprig, HTML-escaping, and resource limit options.
   * @returns Pre-compiled `Template` handle.
   * @throws {TypeError} on wrong argument types.
   * @throws {Error} with `code: TemplateErrorCode`.
   * @example
   * ```ts
   * import { compile } from "vael:template";
   *
   * const tpl = compile("{{ upper .env }}: {{ .port }}");
   * console.log(tpl.render({ env: "prod", port: 8080 }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function compile(
    source: string,
    options?: TemplateOptions,
  ): Template;

  /**
   * Create an empty `TemplateSet` for composing layouts and partials.
   *
   * @remarks Inherits plain-text default (`htmlEscape: false`); set
   * `{ htmlEscape: true }` for HTML layouts. Missing final fields render as
   * `<no value>` unless `{ missingValue: "error" }` is set.
   * @param options Optional Sprig, HTML-escaping, and resource limit options.
   * @returns Empty `TemplateSet` instance.
   * @throws {Error} with `code` `"INVALID_DATA"` on invalid options.
   * @example
   * ```ts
   * import { createTemplateSet } from "vael:template";
   *
   * const set = createTemplateSet({ hermetic: true })
   *   .add("hello", "Hello {{ .who }}");
   * console.log(set.render("hello", { who: "world" }));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function createTemplateSet(options?: TemplateOptions): TemplateSet;

  /**
   * Escape HTML special characters (`&`, `<`, `>`, `"`, `'`) in `input`.
   *
   * @remarks Escapes for HTML text/quoted attribute content only; it is not a
   * URL, JavaScript, or CSS sanitizer and does not carry a `safeHtml` marker.
   * @param input Plain text string to HTML-escape.
   * @returns HTML-escaped string.
   * @throws {Error} with `code` `"INVALID_DATA"` if `input` is not a string.
   * @example
   * ```ts
   * import { escapeHtml } from "vael:template";
   *
   * console.log(escapeHtml("<script>")); // "&lt;script&gt;"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function escapeHtml(input: string): string;
  /**
   * Context helpers available inside a template when `htmlEscape` is on.
   * `safeHtml` is raw only in HTML text. `safeUrl`, `safeJs`, and `safeCss`
   * skip their own language check and still receive HTML attribute escaping
   * or raw-text close-tag checks. They are template functions, not module exports.
   * @since 0.0.0-alpha.20
   */

  /**
   * Default export mirroring the named `vael:template` exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** @since 0.0.0-alpha.0 */
    readonly render: typeof render;
    /** @since 0.0.0-alpha.0 */
    readonly compile: typeof compile;
    /** @since 0.0.0-alpha.0 */
    readonly createTemplateSet: typeof createTemplateSet;
    /** @since 0.0.0-alpha.0 */
    readonly escapeHtml: typeof escapeHtml;
  };

  /**
   * Default export mirroring `render`, `compile`, `createTemplateSet`, and `escapeHtml`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
