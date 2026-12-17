//! Configuration and safety bounds for template parsing and rendering.

/// Hard ceiling on parser/evaluation nesting depth, independent of the
/// caller-supplied [`TemplateOptions::max_nesting_depth`]. Keeps the recursive
/// parser well below the native stack limit.
pub const MAX_NESTING_DEPTH: usize = 128;

/// Hard ceiling for `max_source_length` shared by both JS runtimes (TMPL-09/13).
pub const MAX_SOURCE_LENGTH_CEILING: usize = 16 * 1024 * 1024;
/// Hard ceiling for `max_output_length` shared by both JS runtimes.
pub const MAX_OUTPUT_LENGTH_CEILING: usize = 16 * 1024 * 1024;
/// Hard ceiling for `max_iterations` shared by both JS runtimes.
pub const MAX_ITERATIONS_CEILING: usize = 1_000_000;
/// Hard ceiling for `max_function_calls` shared by both JS runtimes.
pub const MAX_FUNCTION_CALLS_CEILING: usize = 1_000_000;
/// Shared cumulative JSON data string-byte budget (TMPL-08/13).
pub const MAX_DATA_BYTES: usize = 8 * 1024 * 1024;
/// Sandboxed / wasm32 cumulative data string-byte budget.
pub const MAX_DATA_BYTES_SANDBOXED: usize = 1024 * 1024;
/// Shared JSON data nesting depth limit.
pub const MAX_DATA_DEPTH: usize = 128;
/// Shared JSON data node-count limit.
pub const MAX_DATA_NODES: usize = 100_000;

/// What a field access naming nothing produces (TMPL-11).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MissingValue {
    /// Stop rendering with a missing-value diagnostic.
    Error,
    /// Evaluate a missing final field as `nil` (`<no value>` when printed),
    /// so `if`/`with`/`default` can guard optional fields. Missing parents
    /// still error. This is the module default (matching Go's `<no value>`).
    #[default]
    Null,
}

/// Allowance for HTML-escape rewriting expansion over the user source limit,
/// at 128 bytes per `{{` action plus a flat 64 (TMPL-14).
pub(crate) fn rewritten_source_limit(max_source_length: usize, source: &str) -> usize {
    max_source_length
        .saturating_add(source.matches("{{").count().saturating_mul(128))
        .saturating_add(64)
}

/// Options controlling helper registration, HTML escaping, and resource bounds.
///
/// The defaults enable safe Sprig helpers (`sprig: true`), allow all safe
/// helpers (`hermetic: false`), keep plain-text rendering (`html_escape: false`),
/// and mirror [`neotales_gotmpl::ParseOptions`] / [`neotales_gotmpl::RenderOptions`]
/// finite bounds so untrusted templates cannot trigger unbounded memory or CPU use.
///
/// ```
/// use vaeljs_std::template::TemplateOptions;
///
/// let opts = TemplateOptions::default();
/// assert!(opts.sprig);
/// assert!(!opts.hermetic);
/// assert!(!opts.html_escape);
/// assert_eq!(opts.max_source_length, 1_048_576);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateOptions {
    /// Whether to load the safe [`neotales_sprig`] helper set (default: `true`).
    pub sprig: bool,
    /// When `true` and [`Self::sprig`] is `true`, restrict registered Sprig
    /// helpers to [`neotales_sprig::hermetic_names`], omitting clock- and
    /// environment-reading helpers such as `now` and `ago` (default: `false`).
    pub hermetic: bool,
    /// Enable automatic HTML escaping for rendered template expressions while
    /// preserving values marked with `safeHtml` (default: `false`).
    ///
    /// Note that when enabled, each rendered output expression invokes an
    /// internal auto-escape pipeline stage, which counts as one helper
    /// invocation against [`Self::max_function_calls`].
    pub html_escape: bool,
    /// Maximum accepted template source length in UTF-8 bytes (default: `1_048_576`).
    pub max_source_length: usize,
    /// Maximum control-structure and evaluation nesting depth (default: `100`).
    pub max_nesting_depth: usize,
    /// Maximum rendered output length in UTF-8 bytes (default: `4_194_304`).
    pub max_output_length: usize,
    /// Maximum `range` loop iterations in a single render (default: `100_000`).
    pub max_iterations: usize,
    /// Maximum helper function invocations in a single render (default: `100_000`).
    pub max_function_calls: usize,
    /// Missing final-field behavior (default: [`MissingValue::Null`], TMPL-11).
    pub missing_value: MissingValue,
}

impl Default for TemplateOptions {
    fn default() -> Self {
        let parse = neotales_gotmpl::ParseOptions::default();
        let render = neotales_gotmpl::RenderOptions::default();
        Self {
            sprig: true,
            hermetic: false,
            html_escape: false,
            max_source_length: parse.max_source_length,
            max_nesting_depth: parse.max_nesting_depth,
            max_output_length: render.max_output_length,
            max_iterations: render.max_iterations,
            max_function_calls: render.max_function_calls,
            missing_value: MissingValue::Null,
        }
    }
}

impl TemplateOptions {
    /// Creates options with safe defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn effective_max_nesting_depth(&self) -> usize {
        self.max_nesting_depth.min(MAX_NESTING_DEPTH)
    }

    /// Source-length bound after applying the shared ceiling (TMPL-09/13).
    pub(crate) fn effective_max_source_length(&self) -> usize {
        self.max_source_length.min(MAX_SOURCE_LENGTH_CEILING)
    }

    /// Output-length bound after applying the shared ceiling.
    pub(crate) fn effective_max_output_length(&self) -> usize {
        self.max_output_length.min(MAX_OUTPUT_LENGTH_CEILING)
    }

    /// Iteration bound after applying the shared ceiling.
    pub(crate) fn effective_max_iterations(&self) -> usize {
        self.max_iterations.min(MAX_ITERATIONS_CEILING)
    }

    /// Function-call bound after applying the shared ceiling.
    pub(crate) fn effective_max_function_calls(&self) -> usize {
        self.max_function_calls.min(MAX_FUNCTION_CALLS_CEILING)
    }

    pub(crate) fn to_parse_options(
        &self,
        effective_max_source_length: usize,
    ) -> neotales_gotmpl::ParseOptions {
        // `ParseOptions` is `#[non_exhaustive]` in neotales-gotmpl 0.1, so
        // build from the default and mutate the public fields instead of a
        // struct literal.
        let mut options = neotales_gotmpl::ParseOptions::default();
        options.max_source_length = effective_max_source_length;
        options.max_nesting_depth = self.effective_max_nesting_depth();
        options
    }

    pub(crate) fn to_render_options(&self) -> neotales_gotmpl::RenderOptions<'static> {
        // Same construction rule as parse options. Starting from the 0.1
        // default also picks up its new `max_live_value_bytes` ceiling,
        // which VaelJS does not expose as its own option.
        let mut options = neotales_gotmpl::RenderOptions::default();
        options.max_output_length = self.effective_max_output_length();
        options.max_iterations = self.effective_max_iterations();
        options.max_function_calls = self.effective_max_function_calls();
        options.max_nesting_depth = self.effective_max_nesting_depth();
        options.missing_value = match self.missing_value {
            MissingValue::Error => neotales_gotmpl::MissingValueBehavior::Error,
            MissingValue::Null => neotales_gotmpl::MissingValueBehavior::Null,
        };
        options
    }
}
