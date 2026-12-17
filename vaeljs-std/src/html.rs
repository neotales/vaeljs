//! Engine-neutral synchronous HTML5 parser, CSS selector query, and DOM tree
//! manipulation core for `vael:html`.
//!
//! Backed by [`dom_query`] (`html5ever` + `selectors` + `cssparser`), this module
//! enforces `#![forbid(unsafe_code)]`, has zero JavaScript engine (`v8`,
//! `deno_core`, `rquickjs`), zero `tokio`/`hyper`, and zero C dependencies, and
//! compiles cleanly on both native targets and `wasm32-unknown-unknown`.
//!
//! # Architecture
//!
//! [`HtmlStore`] manages an engine-neutral handle table mapping opaque
//! [`DocId`] (`u64`) and [`NodeId`] (`u64`) handles to parsed documents so both
//! V8 (`vaeljs-core`) and QuickJS (`vaeljs-lite-core`) can expose thin
//! `HtmlDocument` / `HtmlElement` wrappers with deterministic `Symbol.dispose`
//! memory reclamation.

use std::collections::{HashMap, HashSet};
use std::fmt;

use dom_query::Matcher;
use dom_query::NodeId as DomNodeId;
use dom_query::NodeRef;
use dom_query::{Document, Selection, local_name};
use thiserror::Error;
use url::Url;

const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const MATHML_NAMESPACE: &str = "http://www.w3.org/1998/Math/MathML";
/// Hard ceiling for a single serialization result (HTML-15).
pub const MAX_HTML_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
/// Marker attribute used only while relocating a fragment into table/foreign context.
const INSERT_SENTINEL_ATTR: &str = "data-vael-html-sentinel";

#[inline]
fn is_html_element(el: &dom_query::Element) -> bool {
    &*el.name.ns == HTML_NAMESPACE
}

/// The canonical `vael:html` import specifier and module registry key.
pub const MODULE_SPECIFIER: &str = "vael:html";

/// Default maximum HTML input size accepted by [`HtmlStore::parse`] and
/// [`HtmlStore::parse_fragment`] (`16 MiB`).
pub const DEFAULT_MAX_HTML_BYTES: usize = 16 * 1024 * 1024;

/// Hard ceiling for `ParseOptions::max_bytes` (`64 MiB`).
pub const MAX_ALLOWED_HTML_BYTES: usize = 64 * 1024 * 1024;

/// Maximum number of concurrently open, undisposed HTML documents per
/// [`HtmlStore`] (`4096`).
pub const MAX_OPEN_DOCUMENTS: usize = 4096;

/// Default maximum element/node count per document (`1_000_000`, HTML-03).
pub const DEFAULT_MAX_HTML_NODES: usize = 1_000_000;
/// Hard ceiling for `ParseOptions::max_nodes` (`8_000_000`).
pub const MAX_ALLOWED_HTML_NODES: usize = 8_000_000;
/// Default maximum element nesting depth per document (`4096`, HTML-03).
///
/// Matches [`MAX_ALLOWED_HTML_DEPTH`] so ordinary documents are not rejected;
/// callers lower `ParseOptions::max_depth` to tighten the budget.
pub const DEFAULT_MAX_HTML_DEPTH: usize = 4096;
/// Hard ceiling for `ParseOptions::max_depth` (`4096`).
pub const MAX_ALLOWED_HTML_DEPTH: usize = 4096;
/// Maximum results materialized by one query call (`1_000_000`, HTML-03).
pub const MAX_QUERY_RESULTS: usize = 1_000_000;

const MAX_CLASS_TOKENS: usize = 4_096;

/// Opaque handle identifying a parsed HTML document or fragment inside
/// [`HtmlStore`].
pub type DocId = u64;

/// Opaque handle identifying an element node within an open HTML document
/// inside [`HtmlStore`].
pub type NodeId = u64;

/// Machine-readable error classification for [`HtmlError`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum HtmlErrorCode {
    /// Operation attempted on a document handle that has already been disposed.
    Disposed,
    /// Document handle does not correspond to an allocated document.
    InvalidDocument,
    /// Node handle does not refer to a valid element in the target document.
    InvalidNode,
    /// CSS selector failed to parse.
    InvalidSelector,
    /// `base_url` option failed URL parsing.
    InvalidUrl,
    /// Option or token argument failed validation.
    InvalidOption,
    /// Attribute or `dataset` key name failed validation.
    InvalidAttribute,
    /// HTML input exceeded the configured `max_bytes` limit.
    TooLarge,
    /// Open document count reached `MAX_OPEN_DOCUMENTS`.
    TooManyDocuments,
    /// A query or child list matched more nodes than `max_query_results`.
    LimitExceeded,
}

impl HtmlErrorCode {
    /// Returns the stable `VAEL_HTML_*` error code identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disposed => "VAEL_HTML_DISPOSED",
            Self::InvalidDocument => "VAEL_HTML_INVALID_DOCUMENT",
            Self::InvalidNode => "VAEL_HTML_INVALID_NODE",
            Self::InvalidSelector => "VAEL_HTML_INVALID_SELECTOR",
            Self::InvalidUrl => "VAEL_HTML_INVALID_URL",
            Self::InvalidOption => "VAEL_HTML_INVALID_OPTION",
            Self::InvalidAttribute => "VAEL_HTML_INVALID_ATTRIBUTE",
            Self::TooLarge => "VAEL_HTML_TOO_LARGE",
            Self::TooManyDocuments => "VAEL_HTML_TOO_MANY_DOCUMENTS",
            Self::LimitExceeded => "VAEL_HTML_LIMIT_EXCEEDED",
        }
    }
}

impl fmt::Display for HtmlErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed error returned by [`HtmlStore`] operations.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
#[non_exhaustive]
pub enum HtmlError {
    /// Document was already disposed via [`HtmlStore::dispose`].
    #[error("HTML document has been disposed")]
    Disposed,

    /// Document handle was never allocated in this store.
    #[error("invalid HTML document handle {doc_id}")]
    InvalidDocument {
        /// Unknown document handle.
        doc_id: DocId,
    },

    /// Node handle does not refer to a valid element in the document.
    #[error("invalid HTML element handle {node_id}")]
    InvalidNode {
        /// Invalid node handle.
        node_id: NodeId,
    },

    /// CSS selector syntax is invalid or unsupported.
    #[error("invalid CSS selector {selector:?}: {reason}")]
    InvalidSelector {
        /// Selector string provided by the caller.
        selector: String,
        /// Parser diagnostic message.
        reason: String,
    },

    /// `base_url` option could not be parsed as an absolute URL.
    #[error("invalid base URL: {reason}")]
    InvalidUrl {
        /// URL parser diagnostic message.
        reason: String,
    },

    /// Caller-supplied option or `classList` token is invalid.
    #[error("invalid HTML option: {reason}")]
    InvalidOption {
        /// Safe validation error description.
        reason: &'static str,
    },

    /// Attribute name or `dataset` key is invalid.
    #[error("invalid HTML attribute or dataset key: {reason}")]
    InvalidAttribute {
        /// Safe validation error description.
        reason: &'static str,
    },

    /// HTML payload exceeded the configured byte limit.
    #[error("HTML input size ({bytes} bytes) exceeds limit ({limit} bytes)")]
    TooLarge {
        /// Actual input byte length.
        bytes: usize,
        /// Configured byte ceiling.
        limit: usize,
    },

    /// Store reached its open-document capacity limit.
    #[error("too many open HTML documents (limit is {limit})")]
    TooManyDocuments {
        /// Maximum simultaneous open documents.
        limit: usize,
    },

    /// A list query matched more results than the configured cap.
    #[error("HTML query matched more than {limit} results")]
    TooManyResults {
        /// Maximum results the caller allowed.
        limit: usize,
    },
}

impl HtmlError {
    /// Returns the machine-readable [`HtmlErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> HtmlErrorCode {
        match self {
            Self::Disposed => HtmlErrorCode::Disposed,
            Self::InvalidDocument { .. } => HtmlErrorCode::InvalidDocument,
            Self::InvalidNode { .. } => HtmlErrorCode::InvalidNode,
            Self::InvalidSelector { .. } => HtmlErrorCode::InvalidSelector,
            Self::InvalidUrl { .. } => HtmlErrorCode::InvalidUrl,
            Self::InvalidOption { .. } => HtmlErrorCode::InvalidOption,
            Self::InvalidAttribute { .. } => HtmlErrorCode::InvalidAttribute,
            Self::TooLarge { .. } => HtmlErrorCode::TooLarge,
            Self::TooManyDocuments { .. } => HtmlErrorCode::TooManyDocuments,
            Self::TooManyResults { .. } => HtmlErrorCode::LimitExceeded,
        }
    }
}

/// Options controlling [`HtmlStore::parse`] and [`HtmlStore::parse_fragment`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ParseOptions {
    /// Optional document base URL used by [`HtmlStore::base_uri`] and
    /// [`HtmlStore::resolve_url`]. Must be an absolute URL when provided.
    pub base_url: Option<String>,
    /// Maximum HTML input size in bytes. Defaults to [`DEFAULT_MAX_HTML_BYTES`]
    /// (`16 MiB`) and must be in `1..=MAX_ALLOWED_HTML_BYTES` (`64 MiB`).
    pub max_bytes: Option<usize>,
    /// Maximum element/node count. Defaults to [`DEFAULT_MAX_HTML_NODES`]
    /// (`1_000_000`); the `<` (tag-open) count is rejected before parsing and
    /// the exact tree size after (HTML-03).
    pub max_nodes: Option<usize>,
    /// Maximum element nesting depth. Defaults to
    /// [`DEFAULT_MAX_HTML_DEPTH`] (`4096`, HTML-03).
    pub max_depth: Option<usize>,
    /// Maximum nodes returned by one query or child list. Defaults to
    /// [`MAX_QUERY_RESULTS`] and is also clamped by `max_nodes`.
    pub max_query_results: Option<usize>,
}

impl ParseOptions {
    /// Creates default [`ParseOptions`] with no `base_url` and the default
    /// `16 MiB` size limit.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// Internal entry stored per open document inside [`HtmlStore`].
struct HtmlDocumentEntry {
    doc: Document,
    base_url: Option<Url>,
    is_fragment: bool,
    max_bytes: usize,
    max_nodes: usize,
    max_depth: usize,
    max_query_results: usize,
    /// HTML-07: memoized effective base URL; invalidated (`base_dirty`) by
    /// any mutation that could add/change/remove a `<base>` element.
    cached_base_url: std::cell::RefCell<Option<Option<Url>>>,
    base_dirty: std::cell::Cell<bool>,
    cumulative_bytes: usize,
    nodes: HashMap<NodeId, DomNodeId>,
    node_ids: HashMap<DomNodeId, NodeId>,
    next_node_id: NodeId,
}

impl fmt::Debug for HtmlDocumentEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HtmlDocumentEntry")
            .field("base_url", &self.base_url.as_ref().map(Url::as_str))
            .field("is_fragment", &self.is_fragment)
            .field("max_bytes", &self.max_bytes)
            .field("max_nodes", &self.max_nodes)
            .field("max_depth", &self.max_depth)
            .field("max_query_results", &self.max_query_results)
            .field("cumulative_bytes", &self.cumulative_bytes)
            .field("interned_nodes", &self.nodes.len())
            .finish()
    }
}

impl HtmlDocumentEntry {
    #[allow(clippy::too_many_arguments)]
    fn new(
        doc: Document,
        base_url: Option<Url>,
        is_fragment: bool,
        max_bytes: usize,
        max_nodes: usize,
        max_depth: usize,
        max_query_results: usize,
        initial_bytes: usize,
    ) -> Self {
        Self {
            doc,
            base_url,
            is_fragment,
            max_bytes,
            max_nodes,
            max_depth,
            max_query_results,
            cached_base_url: std::cell::RefCell::new(None),
            base_dirty: std::cell::Cell::new(true),
            cumulative_bytes: initial_bytes,
            nodes: HashMap::new(),
            node_ids: HashMap::new(),
            next_node_id: 1,
        }
    }

    fn cumulative_bytes_limit(&self) -> usize {
        self.max_bytes.saturating_mul(2).min(MAX_ALLOWED_HTML_BYTES)
    }

    fn validate_mutation_bytes(&self, added_bytes: usize) -> Result<usize, HtmlError> {
        if added_bytes > self.max_bytes {
            return Err(HtmlError::TooLarge {
                bytes: added_bytes,
                limit: self.max_bytes,
            });
        }
        let next_bytes = self.cumulative_bytes.saturating_add(added_bytes);
        let limit = self.cumulative_bytes_limit();
        if next_bytes > limit {
            return Err(HtmlError::TooLarge {
                bytes: next_bytes,
                limit,
            });
        }
        Ok(next_bytes)
    }

    fn validate_mutation(&self, html: &str) -> Result<usize, HtmlError> {
        self.validate_mutation_bytes(html.len())
    }

    fn intern_node(&mut self, dom_id: DomNodeId) -> NodeId {
        if let Some(&existing) = self.node_ids.get(&dom_id) {
            return existing;
        }
        let id = self.next_node_id;
        self.next_node_id = self.next_node_id.wrapping_add(1).max(1);
        self.nodes.insert(id, dom_id);
        self.node_ids.insert(dom_id, id);
        id
    }

    /// Returns the synthetic `<html>` wrapper created by `dom_query::Document::fragment`
    /// so fragment methods can hide it from tree traversal, `parent_element`, `closest`,
    /// `document_element`, and `element_ref` lookups.
    fn fragment_wrapper_id(&self) -> Option<DomNodeId> {
        if !self.is_fragment {
            return None;
        }
        self.doc.root().first_element_child().map(|n| n.id)
    }

    fn query_root(&self) -> Option<NodeRef<'_>> {
        if self.is_fragment {
            self.doc.root().first_element_child()
        } else {
            Some(self.doc.root())
        }
    }

    fn element_ref(&self, node_id: NodeId) -> Result<NodeRef<'_>, HtmlError> {
        let Some(&dom_id) = self.nodes.get(&node_id) else {
            return Err(HtmlError::InvalidNode { node_id });
        };
        let Some(node) = self.doc.tree.get(&dom_id) else {
            return Err(HtmlError::InvalidNode { node_id });
        };
        if !node.is_element() {
            return Err(HtmlError::InvalidNode { node_id });
        }
        if self.fragment_wrapper_id() == Some(dom_id) {
            return Err(HtmlError::InvalidNode { node_id });
        }
        Ok(node)
    }

    fn invalidate_base_cache(&self) {
        self.base_dirty.set(true);
    }

    /// Computes effective `baseURI` per the HTML standard:
    /// the first `<base href="...">` element resolved against `self.base_url`,
    /// or `self.base_url` if no resolvable `<base href>` exists.
    fn effective_base_url(&self) -> Option<Url> {
        if !self.base_dirty.get()
            && let Ok(cache) = self.cached_base_url.try_borrow()
            && let Some(cached) = cache.as_ref()
        {
            return cached.clone();
        }
        let computed = self.compute_effective_base_url();
        if let Ok(mut cache) = self.cached_base_url.try_borrow_mut() {
            *cache = Some(computed.clone());
        }
        self.base_dirty.set(false);
        computed
    }

    fn compute_effective_base_url(&self) -> Option<Url> {
        let root = self.query_root()?;
        let base_href = root
            .descendants_it()
            .filter(|n| n.is_element())
            .find_map(|n| {
                let is_base = n
                    .element_ref()
                    .is_some_and(|el| is_html_element(&el) && el.name.local == local_name!("base"));
                if is_base {
                    get_attr_ci(&n, "href")
                } else {
                    None
                }
            });

        if let Some(raw_href) = base_href {
            let trimmed = raw_href.trim_matches(|c: char| c.is_ascii_whitespace());
            if let Ok(abs) = Url::parse(trimmed) {
                return Some(abs);
            }
            if let Some(ref doc_base) = self.base_url
                && let Ok(joined) = doc_base.join(trimmed)
            {
                return Some(joined);
            }
        }

        self.base_url.clone()
    }
}

/// Engine-neutral bounded store of parsed HTML documents and element handles.
///
/// Each parsed document is assigned a monotonically increasing [`DocId`] that
/// is never reused after [`HtmlStore::dispose`]. Element nodes are exposed as
/// document-scoped [`NodeId`] handles.
#[derive(Debug)]
pub struct HtmlStore {
    max_open: usize,
    documents: HashMap<DocId, HtmlDocumentEntry>,
    next_doc_id: DocId,
}

impl Default for HtmlStore {
    fn default() -> Self {
        Self::new()
    }
}

impl HtmlStore {
    /// Creates an empty [`HtmlStore`] capped at [`MAX_OPEN_DOCUMENTS`] (`4096`).
    #[must_use]
    pub fn new() -> Self {
        Self::with_max_documents(MAX_OPEN_DOCUMENTS)
    }

    /// Creates an empty [`HtmlStore`] with a custom open-document ceiling
    /// (clamped to `1..=MAX_OPEN_DOCUMENTS`).
    #[must_use]
    pub fn with_max_documents(max_open: usize) -> Self {
        Self {
            max_open: max_open.clamp(1, MAX_OPEN_DOCUMENTS),
            documents: HashMap::new(),
            next_doc_id: 1,
        }
    }

    /// Returns the number of currently open, undisposed documents.
    #[must_use]
    pub fn len(&self) -> usize {
        self.documents.len()
    }

    /// Returns `true` if no documents are currently open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }

    /// Returns `true` if `doc_id` was previously allocated and has since been
    /// disposed (or is otherwise no longer open).
    #[must_use]
    pub fn is_disposed(&self, doc_id: DocId) -> bool {
        doc_id >= 1 && doc_id < self.next_doc_id && !self.documents.contains_key(&doc_id)
    }

    /// Confirms `doc_id` is open and `node_id` still names an element.
    ///
    /// Bindings call this after the receiver brand check and before converting
    /// a large JavaScript string, so a disposed document fails with
    /// [`HtmlError::Disposed`] without copying the argument.
    pub fn require_live(&self, doc_id: DocId, node_id: NodeId) -> Result<(), HtmlError> {
        let entry = self.entry(doc_id)?;
        entry.element_ref(node_id).map(|_| ())
    }

    fn entry(&self, doc_id: DocId) -> Result<&HtmlDocumentEntry, HtmlError> {
        if let Some(entry) = self.documents.get(&doc_id) {
            Ok(entry)
        } else if doc_id >= 1 && doc_id < self.next_doc_id {
            Err(HtmlError::Disposed)
        } else {
            Err(HtmlError::InvalidDocument { doc_id })
        }
    }

    fn entry_mut(&mut self, doc_id: DocId) -> Result<&mut HtmlDocumentEntry, HtmlError> {
        let next = self.next_doc_id;
        if let Some(entry) = self.documents.get_mut(&doc_id) {
            Ok(entry)
        } else if doc_id >= 1 && doc_id < next {
            Err(HtmlError::Disposed)
        } else {
            Err(HtmlError::InvalidDocument { doc_id })
        }
    }

    fn insert_document(
        &mut self,
        html: &str,
        opts: ParseOptions,
        is_fragment: bool,
    ) -> Result<DocId, HtmlError> {
        if self.documents.len() >= self.max_open {
            return Err(HtmlError::TooManyDocuments {
                limit: self.max_open,
            });
        }

        let max_bytes = validate_max_bytes(opts.max_bytes)?;
        if html.len() > max_bytes {
            return Err(HtmlError::TooLarge {
                bytes: html.len(),
                limit: max_bytes,
            });
        }
        let max_nodes = validate_max_nodes(opts.max_nodes)?;
        let max_depth = validate_max_depth(opts.max_depth)?;
        let max_query_results = validate_max_query_results(opts.max_query_results)?;
        // HTML-03: every element needs a `<`, so a pre-parse tag-open count
        // bounds node allocation before the parser runs.
        let tag_opens = html.bytes().filter(|&b| b == b'<').count();
        if tag_opens > max_nodes {
            return Err(HtmlError::TooLarge {
                bytes: tag_opens,
                limit: max_nodes,
            });
        }

        let base_url = match opts.base_url {
            Some(raw) => Some(Url::parse(&raw).map_err(|err| HtmlError::InvalidUrl {
                reason: err.to_string(),
            })?),
            None => None,
        };

        let doc = if is_fragment {
            Document::fragment(html)
        } else {
            Document::from(html)
        };
        // HTML-03: exact post-parse node/depth budgets.
        let node_total = doc.tree.len();
        if node_total > max_nodes {
            return Err(HtmlError::TooLarge {
                bytes: node_total,
                limit: max_nodes,
            });
        }
        let depth = document_max_depth(&doc);
        if depth > max_depth {
            return Err(HtmlError::TooLarge {
                bytes: depth,
                limit: max_depth,
            });
        }

        let doc_id = self.next_doc_id;
        self.next_doc_id = self
            .next_doc_id
            .checked_add(1)
            .ok_or(HtmlError::TooManyDocuments {
                limit: self.max_open,
            })?;

        self.documents.insert(
            doc_id,
            HtmlDocumentEntry::new(
                doc,
                base_url,
                is_fragment,
                max_bytes,
                max_nodes,
                max_depth,
                max_query_results,
                html.len(),
            ),
        );
        Ok(doc_id)
    }

    /// Parses a full HTML5 document string and returns its [`DocId`].
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::InvalidOption`] if `opts.max_bytes` is `0` or
    /// exceeds [`MAX_ALLOWED_HTML_BYTES`], [`HtmlError::TooLarge`] if `html`
    /// exceeds `max_bytes`, [`HtmlError::InvalidUrl`] if `opts.base_url` is not
    /// a valid absolute URL, or [`HtmlError::TooManyDocuments`] if the store
    /// is full.
    pub fn parse(&mut self, html: &str, opts: ParseOptions) -> Result<DocId, HtmlError> {
        self.insert_document(html, opts, false)
    }

    /// Parses an HTML5 fragment string in a `<body>` context and returns its
    /// [`DocId`].
    ///
    /// Internally, [`dom_query::Document::fragment`] attaches top-level fragment
    /// nodes beneath a synthetic `<html>` wrapper element under `doc.root()`.
    /// [`HtmlStore`] masks that synthetic wrapper from [`HtmlStore::head`],
    /// [`HtmlStore::body`], [`HtmlStore::document_element`],
    /// [`HtmlStore::parent_element`], [`HtmlStore::closest`],
    /// [`HtmlStore::doc_outer_html`], and `query_selector(..., "html")`,
    /// though CSS descendant selectors matching ancestor chains against the
    /// underlying tree (such as `"html > div"`) can still see the internal
    /// wrapper.
    ///
    /// # Errors
    ///
    /// Returns the same validation and capacity errors as [`HtmlStore::parse`].
    pub fn parse_fragment(&mut self, html: &str, opts: ParseOptions) -> Result<DocId, HtmlError> {
        self.insert_document(html, opts, true)
    }

    /// Disposes `doc_id` and immediately frees its parsed DOM tree.
    ///
    /// Idempotent: returns `true` if the document was open and removed, or
    /// `false` if it was already disposed or never existed.
    pub fn dispose(&mut self, doc_id: DocId) -> bool {
        self.documents.remove(&doc_id).is_some()
    }

    // -------------------------------------------------------------------------
    // Querying
    // -------------------------------------------------------------------------

    /// Returns the first descendant element matching `selector` within
    /// `scope_node` (or the entire document if `scope_node` is `None`).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`],
    /// [`HtmlError::InvalidNode`], or [`HtmlError::InvalidSelector`].
    pub fn query_selector(
        &mut self,
        doc_id: DocId,
        scope_node: Option<NodeId>,
        selector: &str,
    ) -> Result<Option<NodeId>, HtmlError> {
        // HTML-12: disposed/invalid handles report DISPOSED before selector
        // validation errors.
        let entry = self.entry_mut(doc_id)?;
        let _ = resolve_scope(entry, scope_node)?;
        let matcher = parse_selector(selector)?;
        let matched = {
            let scope = resolve_scope(entry, scope_node)?;
            scope.and_then(|root| {
                find_descendant_matches(root, &matcher, true, 1)
                    .ok()
                    .and_then(|matched| matched.into_iter().next())
            })
        };
        Ok(matched.map(|id| entry.intern_node(id)))
    }

    /// Returns all descendant elements matching `selector` in document order
    /// within `scope_node` (or the entire document if `scope_node` is `None`).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`],
    /// [`HtmlError::InvalidNode`], or [`HtmlError::InvalidSelector`].
    pub fn query_selector_all(
        &mut self,
        doc_id: DocId,
        scope_node: Option<NodeId>,
        selector: &str,
    ) -> Result<Vec<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let _ = resolve_scope(entry, scope_node)?;
        let matcher = parse_selector(selector)?;
        let matched = {
            let scope = resolve_scope(entry, scope_node)?;
            let cap = query_cap(entry);
            scope.map_or_else(
                || Ok(Vec::new()),
                |root| find_descendant_matches(root, &matcher, false, cap),
            )?
        };
        Ok(matched
            .into_iter()
            .map(|id| entry.intern_node(id))
            .collect())
    }

    /// Returns the first element in document order whose `id` attribute equals
    /// `id`, or `None` if no matching element exists (or `id` is empty).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`] or [`HtmlError::InvalidDocument`].
    pub fn get_element_by_id(
        &mut self,
        doc_id: DocId,
        id: &str,
    ) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        if id.is_empty() {
            return Ok(None);
        }
        let found = entry.query_root().and_then(|root| {
            root.descendants_it()
                .filter(|n| n.is_element())
                .find(|n| n.id_attr().is_some_and(|val| val.as_ref() == id))
                .map(|n| n.id)
        });
        Ok(found.map(|dom_id| entry.intern_node(dom_id)))
    }

    /// Returns all descendant elements matching `tag` (ASCII case-insensitive
    /// for HTML elements, or `"*"` for all elements) within `scope_node` (or
    /// the document if `None`).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn get_elements_by_tag_name(
        &mut self,
        doc_id: DocId,
        scope_node: Option<NodeId>,
        tag: &str,
    ) -> Result<Vec<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let cap = query_cap(entry);
        let matched = {
            let scope = resolve_scope(entry, scope_node)?;
            let mut matched = Vec::new();
            if let Some(root) = scope {
                for node in root.descendants_it() {
                    let hit = node.element_ref().is_some_and(|el| {
                        if tag == "*" {
                            true
                        } else if is_html_element(&el) {
                            str::eq_ignore_ascii_case(&el.name.local, tag)
                        } else {
                            &*el.name.local == tag
                        }
                    });
                    if !hit {
                        continue;
                    }
                    if matched.len() == cap {
                        return Err(too_many_results(cap.saturating_add(1), cap));
                    }
                    matched.push(node.id);
                }
            }
            matched
        };
        Ok(matched
            .into_iter()
            .map(|id| entry.intern_node(id))
            .collect())
    }

    /// Returns all descendant elements possessing every ASCII-whitespace-separated
    /// class token in `class_names` within `scope_node` (or the document if
    /// `None`).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn get_elements_by_class_name(
        &mut self,
        doc_id: DocId,
        scope_node: Option<NodeId>,
        class_names: &str,
    ) -> Result<Vec<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let tokens: Vec<&str> = class_names.split_ascii_whitespace().collect();
        if tokens.is_empty() {
            // Still validate `scope_node` when supplied.
            let _ = resolve_scope(entry, scope_node)?;
            return Ok(Vec::new());
        }
        let cap = query_cap(entry);
        let matched = {
            let scope = resolve_scope(entry, scope_node)?;
            let mut matched = Vec::new();
            if let Some(root) = scope {
                for node in root.descendants_it() {
                    let hit = node
                        .element_ref()
                        .is_some_and(|el| tokens.iter().all(|tok| el.has_class(tok)));
                    if !hit {
                        continue;
                    }
                    if matched.len() == cap {
                        return Err(too_many_results(cap.saturating_add(1), cap));
                    }
                    matched.push(node.id);
                }
            }
            matched
        };
        Ok(matched
            .into_iter()
            .map(|id| entry.intern_node(id))
            .collect())
    }

    /// Returns the closest ancestor element (starting with `node_id` itself)
    /// that matches `selector`, or `None` if no ancestor matches.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`],
    /// [`HtmlError::InvalidNode`], or [`HtmlError::InvalidSelector`].
    pub fn closest(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        selector: &str,
    ) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let _ = entry.element_ref(node_id)?;
        let matcher = parse_selector(selector)?;
        let wrapper_id = entry.fragment_wrapper_id();
        let found = {
            let node = entry.element_ref(node_id)?;
            if node.is_match(&matcher) {
                Some(node.id)
            } else {
                node.ancestors_it(None)
                    .take_while(|anc| Some(anc.id) != wrapper_id)
                    .find(|anc| anc.is_element() && anc.is_match(&matcher))
                    .map(|anc| anc.id)
            }
        };
        Ok(found.map(|id| entry.intern_node(id)))
    }

    /// Returns `true` if `node_id` matches `selector`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`],
    /// [`HtmlError::InvalidNode`], or [`HtmlError::InvalidSelector`].
    pub fn matches(
        &self,
        doc_id: DocId,
        node_id: NodeId,
        selector: &str,
    ) -> Result<bool, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let matcher = parse_selector(selector)?;
        Ok(node.is_match(&matcher))
    }

    // -------------------------------------------------------------------------
    // Document properties
    // -------------------------------------------------------------------------

    /// Returns the document title (first `<title>` element's text with ASCII
    /// whitespace collapsed and trimmed), or `""` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`] or [`HtmlError::InvalidDocument`].
    pub fn title(&self, doc_id: DocId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let Some(root) = entry.query_root() else {
            return Ok(String::new());
        };
        let raw = root
            .descendants_it()
            .find(|n| {
                n.element_ref()
                    .is_some_and(|el| is_html_element(&el) && el.name.local == local_name!("title"))
            })
            .map(|n| n.text().to_string())
            .unwrap_or_default();
        Ok(collapse_ascii_whitespace(&raw))
    }

    /// Returns the document's `<head>` element handle, or `None` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`] or [`HtmlError::InvalidDocument`].
    pub fn head(&mut self, doc_id: DocId) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        if entry.is_fragment {
            return Ok(None);
        }
        let id = entry.doc.head().map(|n| n.id);
        Ok(id.map(|dom_id| entry.intern_node(dom_id)))
    }

    /// Returns the document's `<body>` element handle, or `None` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`] or [`HtmlError::InvalidDocument`].
    pub fn body(&mut self, doc_id: DocId) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        if entry.is_fragment {
            return Ok(None);
        }
        let id = entry.doc.body().map(|n| n.id);
        Ok(id.map(|dom_id| entry.intern_node(dom_id)))
    }

    /// Returns the root element (`<html>`) of a full document, or `None` for
    /// fragments or if removed.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`] or [`HtmlError::InvalidDocument`].
    pub fn document_element(&mut self, doc_id: DocId) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        if entry.is_fragment {
            return Ok(None);
        }
        let id = entry.doc.root().first_element_child().map(|n| n.id);
        Ok(id.map(|dom_id| entry.intern_node(dom_id)))
    }

    /// Returns the effective `baseURI` of the document, respecting `<base href>`
    /// resolved against `ParseOptions::base_url`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`] or [`HtmlError::InvalidDocument`].
    pub fn base_uri(&self, doc_id: DocId) -> Result<Option<String>, HtmlError> {
        let entry = self.entry(doc_id)?;
        Ok(entry.effective_base_url().map(|u| u.into()))
    }

    /// Serializes the full document (or fragment contents) to an HTML string.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`] or [`HtmlError::InvalidDocument`].
    pub fn doc_outer_html(&self, doc_id: DocId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        if entry.is_fragment {
            match entry.query_root() {
                Some(root) => serialize_html(root, false),
                None => Ok(String::new()),
            }
        } else {
            serialize_html(entry.doc.root(), true)
        }
    }

    /// Returns the concatenated text content of the document (or fragment).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`] or [`HtmlError::InvalidDocument`].
    pub fn doc_text_content(&self, doc_id: DocId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        Ok(entry
            .query_root()
            .map(|r| r.text().to_string())
            .unwrap_or_default())
    }

    // -------------------------------------------------------------------------
    // Element tree traversal
    // -------------------------------------------------------------------------

    /// Returns the parent element of `node_id`, or `None` if `node_id` has no
    /// element parent.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn parent_element(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
    ) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let wrapper_id = entry.fragment_wrapper_id();
        let parent_id = {
            let node = entry.element_ref(node_id)?;
            node.parent()
                .filter(|p| p.is_element() && Some(p.id) != wrapper_id)
                .map(|p| p.id)
        };
        Ok(parent_id.map(|id| entry.intern_node(id)))
    }

    /// Returns the direct child elements of `node_id` in tree order.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn children(&mut self, doc_id: DocId, node_id: NodeId) -> Result<Vec<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let cap = query_cap(entry);
        let child_ids: Vec<DomNodeId> = {
            let node = entry.element_ref(node_id)?;
            let mut ids = Vec::new();
            let mut child = node.first_child();
            while let Some(current) = child {
                let next = current.next_sibling();
                if current.is_element() {
                    if ids.len() == cap {
                        return Err(too_many_results(cap.saturating_add(1), cap));
                    }
                    ids.push(current.id);
                }
                child = next;
            }
            ids
        };
        Ok(child_ids
            .into_iter()
            .map(|id| entry.intern_node(id))
            .collect())
    }

    /// Returns the first direct child element of `node_id`, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn first_element_child(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
    ) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let id = {
            let node = entry.element_ref(node_id)?;
            node.first_element_child().map(|n| n.id)
        };
        Ok(id.map(|dom_id| entry.intern_node(dom_id)))
    }

    /// Returns the last direct child element of `node_id`, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn last_element_child(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
    ) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let id = {
            let node = entry.element_ref(node_id)?;
            node.children_it(true)
                .find(|c| c.is_element())
                .map(|c| c.id)
        };
        Ok(id.map(|dom_id| entry.intern_node(dom_id)))
    }

    /// Returns the next sibling element of `node_id`, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn next_element_sibling(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
    ) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let id = {
            let node = entry.element_ref(node_id)?;
            node.next_element_sibling().map(|n| n.id)
        };
        Ok(id.map(|dom_id| entry.intern_node(dom_id)))
    }

    /// Returns the previous sibling element of `node_id`, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn previous_element_sibling(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
    ) -> Result<Option<NodeId>, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let id = {
            let node = entry.element_ref(node_id)?;
            node.prev_element_sibling().map(|n| n.id)
        };
        Ok(id.map(|dom_id| entry.intern_node(dom_id)))
    }

    // -------------------------------------------------------------------------
    // Element identity & attributes
    // -------------------------------------------------------------------------

    /// Returns the element's tag name (ASCII uppercase for HTML elements per
    /// the DOM standard).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn tag_name(&self, doc_id: DocId, node_id: NodeId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let el = node
            .element_ref()
            .ok_or(HtmlError::InvalidNode { node_id })?;
        let local: &str = &el.name.local;
        if is_html_element(&el) {
            Ok(local.to_ascii_uppercase())
        } else {
            Ok(local.to_owned())
        }
    }

    /// Returns the element's local name (lowercase for HTML elements).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn local_name(&self, doc_id: DocId, node_id: NodeId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let el = node
            .element_ref()
            .ok_or(HtmlError::InvalidNode { node_id })?;
        Ok((*el.name.local).to_owned())
    }

    /// Returns the element's `id` attribute value, or `""` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn id(&self, doc_id: DocId, node_id: NodeId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        Ok(node.id_attr().map(|s| s.to_string()).unwrap_or_default())
    }

    /// Sets the element's `id` attribute value.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn set_id(&mut self, doc_id: DocId, node_id: NodeId, id: &str) -> Result<(), HtmlError> {
        self.set_attribute(doc_id, node_id, "id", id)
    }

    /// Returns the element's `class` attribute value, or `""` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn class_name(&self, doc_id: DocId, node_id: NodeId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        Ok(node.class().map(|s| s.to_string()).unwrap_or_default())
    }

    /// Sets the element's `class` attribute value.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn set_class_name(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        value: &str,
    ) -> Result<(), HtmlError> {
        self.set_attribute(doc_id, node_id, "class", value)
    }

    /// Returns the ordered list of unique class tokens on `node_id`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn class_list(&self, doc_id: DocId, node_id: NodeId) -> Result<Vec<String>, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let raw = node.class().map(|s| s.to_string()).unwrap_or_default();
        Ok(dedup_tokens(&raw))
    }

    /// Returns `true` if `node_id`'s class list contains `token`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn class_list_contains(
        &self,
        doc_id: DocId,
        node_id: NodeId,
        token: &str,
    ) -> Result<bool, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        if token.is_empty() || token.chars().any(|c| c.is_ascii_whitespace()) {
            return Ok(false);
        }
        Ok(node.has_class(token))
    }

    /// Adds one or more class tokens to `node_id`, preserving order and
    /// deduplicating existing tokens.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::InvalidOption`] if any token is empty or contains
    /// ASCII whitespace, or [`HtmlError::Disposed`] / [`HtmlError::InvalidDocument`]
    /// / [`HtmlError::InvalidNode`].
    pub fn class_list_add(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        tokens: &[&str],
    ) -> Result<(), HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let _ = entry.element_ref(node_id)?;
        for tok in tokens {
            validate_class_token(tok)?;
        }
        if tokens.is_empty() {
            return Ok(());
        }
        let (list, added_bytes) = {
            let node = entry.element_ref(node_id)?;
            let existing_raw = node.class().map(|s| s.to_string()).unwrap_or_default();
            let mut list = dedup_tokens(&existing_raw);
            let mut seen: HashSet<String> = list.iter().cloned().collect();
            let mut added_bytes = 0usize;
            for tok in tokens {
                if seen.insert((*tok).to_owned()) {
                    if !list.is_empty() {
                        added_bytes = added_bytes.saturating_add(1);
                    }
                    added_bytes = added_bytes.saturating_add(tok.len());
                    if list.len() >= MAX_CLASS_TOKENS || added_bytes > entry.max_bytes {
                        return Err(HtmlError::TooLarge {
                            bytes: added_bytes,
                            limit: entry.max_bytes,
                        });
                    }
                    list.push((*tok).to_owned());
                }
            }
            (list, added_bytes)
        };
        let next_bytes = entry.validate_mutation_bytes(added_bytes)?;
        {
            let node = entry.element_ref(node_id)?;
            node.set_attr("class", &list.join(" "));
        }
        entry.cumulative_bytes = next_bytes;
        Ok(())
    }

    /// Removes one or more class tokens from `node_id`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::InvalidOption`] if any token is empty or contains
    /// ASCII whitespace, or [`HtmlError::Disposed`] / [`HtmlError::InvalidDocument`]
    /// / [`HtmlError::InvalidNode`].
    pub fn class_list_remove(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        tokens: &[&str],
    ) -> Result<(), HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let node = entry.element_ref(node_id)?;
        for tok in tokens {
            validate_class_token(tok)?;
        }
        if tokens.is_empty() {
            return Ok(());
        }
        if let Some(existing_raw) = node.class() {
            let drop: HashSet<&str> = tokens.iter().copied().collect();
            let mut list = dedup_tokens(&existing_raw);
            list.retain(|existing| !drop.contains(existing.as_str()));
            node.set_attr("class", &list.join(" "));
        }
        Ok(())
    }

    /// Toggles `token` on `node_id` (or forces presence when `force` is
    /// `Some`), returning whether `token` is present afterwards.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::InvalidOption`] if `token` is empty or contains
    /// ASCII whitespace, or [`HtmlError::Disposed`] / [`HtmlError::InvalidDocument`]
    /// / [`HtmlError::InvalidNode`].
    pub fn class_list_toggle(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        token: &str,
        force: Option<bool>,
    ) -> Result<bool, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let node = entry.element_ref(node_id)?;
        validate_class_token(token)?;
        let existing_raw = node.class().map(|s| s.to_string()).unwrap_or_default();
        let mut list = dedup_tokens(&existing_raw);
        let contains = list.iter().any(|c| c == token);

        let should_add = force.unwrap_or(!contains);
        if should_add && !contains && list.len() >= MAX_CLASS_TOKENS {
            return Err(HtmlError::TooLarge {
                bytes: list.len().saturating_add(1),
                limit: MAX_CLASS_TOKENS,
            });
        }
        if should_add {
            if !contains {
                // HTML-04: toggle charges the mutation budget like add/replace.
                let added_bytes = token
                    .len()
                    .saturating_add(if list.is_empty() { 0 } else { 1 });
                let next_bytes = entry.validate_mutation_bytes(added_bytes)?;
                list.push(token.to_owned());
                node.set_attr("class", &list.join(" "));
                entry.cumulative_bytes = next_bytes;
            }
            Ok(true)
        } else {
            if contains {
                list.retain(|c| c != token);
                node.set_attr("class", &list.join(" "));
            }
            Ok(false)
        }
    }

    /// Replaces `old_token` with `new_token` in place, returning `true` if
    /// `old_token` was present and replaced.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::InvalidOption`] if either token is empty or
    /// contains ASCII whitespace, or [`HtmlError::Disposed`] /
    /// [`HtmlError::InvalidDocument`] / [`HtmlError::InvalidNode`].
    pub fn class_list_replace(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        old_token: &str,
        new_token: &str,
    ) -> Result<bool, HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let _ = entry.element_ref(node_id)?;
        validate_class_token(old_token)?;
        validate_class_token(new_token)?;
        let replaced = {
            let node = entry.element_ref(node_id)?;
            let Some(existing_raw) = node.class() else {
                return Ok(false);
            };
            let list = dedup_tokens(&existing_raw);
            if !list.iter().any(|c| c == old_token) {
                return Ok(false);
            }
            let mut seen = HashSet::new();
            let mut replaced = Vec::with_capacity(list.len());
            for item in list {
                let candidate = if item == old_token {
                    new_token.to_owned()
                } else {
                    item
                };
                if seen.insert(candidate.clone()) {
                    replaced.push(candidate);
                }
            }
            replaced
        };
        let added_bytes = if new_token == old_token {
            0
        } else {
            new_token.len()
        };
        let next_bytes = entry.validate_mutation_bytes(added_bytes)?;
        {
            let node = entry.element_ref(node_id)?;
            node.set_attr("class", &replaced.join(" "));
        }
        entry.cumulative_bytes = next_bytes;
        Ok(true)
    }

    /// Returns the value of attribute `name` on `node_id`, or `None` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn get_attribute(
        &self,
        doc_id: DocId,
        node_id: NodeId,
        name: &str,
    ) -> Result<Option<String>, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        Ok(get_attr_ci(&node, name))
    }

    /// Sets attribute `name` to `value` on `node_id`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::InvalidAttribute`] if `name` is invalid, or
    /// [`HtmlError::Disposed`] / [`HtmlError::InvalidDocument`] /
    /// [`HtmlError::InvalidNode`].
    pub fn set_attribute(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        name: &str,
        value: &str,
    ) -> Result<(), HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let _ = entry.element_ref(node_id)?;
        validate_attr_name(name)?;
        let next_bytes = entry.validate_mutation_bytes(name.len().saturating_add(value.len()))?;
        {
            let node = entry.element_ref(node_id)?;
            let is_html = node.element_ref().is_some_and(|el| is_html_element(&el));
            let normalized = if is_html {
                name.to_ascii_lowercase()
            } else {
                name.to_owned()
            };
            node.update(|tree_node| {
                if let Some(el) = tree_node.as_element_mut() {
                    if let Some(attr) = el
                        .attrs
                        .iter_mut()
                        .find(|a| attr_matches_name(a, &normalized, is_html))
                    {
                        attr.value.clear();
                        attr.value.push_slice(value);
                    } else {
                        let mut existing = std::mem::take(&mut el.attrs);
                        el.set_attr(&normalized, value);
                        if let Some(new_attr) = el.attrs.pop() {
                            existing.push(new_attr);
                        }
                        el.attrs = existing;
                    }
                }
            });
        }
        entry.cumulative_bytes = next_bytes;
        entry.invalidate_base_cache();
        Ok(())
    }

    /// Removes attribute `name` from `node_id`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn remove_attribute(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        name: &str,
    ) -> Result<(), HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let is_html = node.element_ref().is_some_and(|el| is_html_element(&el));
        node.update(|tree_node| {
            if let Some(el) = tree_node.as_element_mut() {
                el.attrs.retain(|a| !attr_matches_name(a, name, is_html));
            }
        });
        entry.invalidate_base_cache();
        Ok(())
    }

    /// Returns `true` if `node_id` has attribute `name`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn has_attribute(
        &self,
        doc_id: DocId,
        node_id: NodeId,
        name: &str,
    ) -> Result<bool, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        Ok(get_attr_ci(&node, name).is_some())
    }

    /// Returns the attribute names of `node_id` in order.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn get_attribute_names(
        &self,
        doc_id: DocId,
        node_id: NodeId,
    ) -> Result<Vec<String>, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let el = node
            .element_ref()
            .ok_or(HtmlError::InvalidNode { node_id })?;
        Ok(el.attrs.iter().map(attr_qualified_name).collect())
    }

    /// Returns `(camelCaseKey, value)` pairs for all `data-*` attributes on
    /// `node_id`, converting `data-foo-bar` to `fooBar` per the HTML standard.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn dataset(
        &self,
        doc_id: DocId,
        node_id: NodeId,
    ) -> Result<Vec<(String, String)>, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let el = node
            .element_ref()
            .ok_or(HtmlError::InvalidNode { node_id })?;
        let mut out = Vec::new();
        for attr in &el.attrs {
            if attr.name.prefix.is_none()
                && let Some(key) = attr_to_dataset_key(&attr.name.local)
            {
                out.push((key, attr.value.as_ref().to_owned()));
            }
        }
        Ok(out)
    }

    /// Sets a `data-*` attribute on `node_id` from a camelCase `dataset` key
    /// (converting `fooBar` to `data-foo-bar`).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::InvalidAttribute`] if `key` cannot map to a valid
    /// `data-*` attribute, or [`HtmlError::Disposed`] /
    /// [`HtmlError::InvalidDocument`] / [`HtmlError::InvalidNode`].
    pub fn set_dataset(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        key: &str,
        value: &str,
    ) -> Result<(), HtmlError> {
        let attr_name = dataset_key_to_attr(key)?;
        self.set_attribute(doc_id, node_id, &attr_name, value)
    }

    /// Removes the `data-*` attribute corresponding to camelCase `dataset`
    /// `key` from `node_id`.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::InvalidAttribute`] if `key` cannot map to a valid
    /// `data-*` attribute, or [`HtmlError::Disposed`] /
    /// [`HtmlError::InvalidDocument`] / [`HtmlError::InvalidNode`].
    pub fn remove_dataset(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        key: &str,
    ) -> Result<(), HtmlError> {
        let attr_name = dataset_key_to_attr(key)?;
        self.remove_attribute(doc_id, node_id, &attr_name)
    }

    // -------------------------------------------------------------------------
    // Content & scraping helpers
    // -------------------------------------------------------------------------

    /// Returns the concatenated text of `node_id` and all its descendants.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn text_content(&self, doc_id: DocId, node_id: NodeId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        Ok(node.text().to_string())
    }

    /// Returns the concatenated text of direct text child nodes of `node_id`
    /// only (excluding descendant elements' text).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn own_text(&self, doc_id: DocId, node_id: NodeId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        Ok(node.immediate_text().to_string())
    }

    /// Serializes the child nodes of `node_id` as an HTML string.
    ///
    /// `<template>` contents live in a separate fragment, not as element
    /// children. This method serializes that fragment so `innerHTML` round-trips
    /// template markup (HTML-11). `dom_query` does not expose a template-content
    /// accessor, so the fragment root is read from the public `template_contents`
    /// field.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn inner_html(&self, doc_id: DocId, node_id: NodeId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let template_root = node.element_ref().and_then(|el| {
            str::eq_ignore_ascii_case(&el.name.local, "template")
                .then_some(el.template_contents)
                .flatten()
        });
        if let Some(contents_id) = template_root {
            let frag = NodeRef::new(contents_id, node.tree);
            return serialize_html(frag, false);
        }
        let raw_text = node
            .element_ref()
            .is_some_and(|el| is_html_element(&el) && is_raw_text_element(&el.name.local));
        serialize_html_raw(node, false, raw_text)
    }

    /// Serializes `node_id` and its descendants as an HTML string.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn outer_html(&self, doc_id: DocId, node_id: NodeId) -> Result<String, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        serialize_html(node, true)
    }

    /// Resolves the URL stored in attribute `attr` (default `"href"`) on
    /// `node_id` against the document's effective `baseURI` (`<base href>`
    /// resolved over `ParseOptions::base_url`).
    ///
    /// This is URL resolution, not sanitization. `javascript:` and `data:`
    /// values are returned unchanged when they parse. Use
    /// [`Self::resolve_safe_url`] when the result will be placed in `href`/`src`.
    ///
    /// Returns `Ok(None)` if the attribute is absent or if the attribute holds
    /// a relative/malformed URL when no effective base URL is available.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn resolve_url(
        &self,
        doc_id: DocId,
        node_id: NodeId,
        attr: Option<&str>,
    ) -> Result<Option<String>, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let attr_name = attr.unwrap_or("href");
        let Some(raw_val) = get_attr_ci(&node, attr_name) else {
            return Ok(None);
        };
        let trimmed = raw_val.trim_matches(|c: char| c.is_ascii_whitespace());

        if let Some(base) = entry.effective_base_url() {
            return Ok(base.join(trimmed).ok().map(String::from));
        }

        Ok(Url::parse(trimmed).ok().map(String::from))
    }

    /// Like [`Self::resolve_url`], but returns `Ok(None)` unless the resolved
    /// URL uses `http`, `https`, `mailto`, or `tel` (HTML-10).
    ///
    /// Relative values are safe only after they resolve against the document
    /// base into one of those schemes. `javascript:` and `data:` are dropped.
    ///
    /// # Errors
    ///
    /// Returns the same handle errors as [`Self::resolve_url`].
    pub fn resolve_safe_url(
        &self,
        doc_id: DocId,
        node_id: NodeId,
        attr: Option<&str>,
    ) -> Result<Option<String>, HtmlError> {
        Ok(self
            .resolve_url(doc_id, node_id, attr)?
            .filter(|url| is_safe_resolved_url(url)))
    }

    /// Reports whether the raw attribute value is a safe URL (relative, `http`,
    /// `https`, `mailto`, `tel`), without resolving or mutating (HTML-10).
    ///
    /// # Errors
    ///
    /// Returns the same handle errors as [`Self::resolve_url`].
    pub fn is_safe_url(
        &self,
        doc_id: DocId,
        node_id: NodeId,
        attr: Option<&str>,
    ) -> Result<bool, HtmlError> {
        let entry = self.entry(doc_id)?;
        let node = entry.element_ref(node_id)?;
        let attr_name = attr.unwrap_or("href");
        let Some(raw_val) = get_attr_ci(&node, attr_name) else {
            return Ok(false);
        };
        let trimmed = raw_val.trim_matches(|c: char| c.is_ascii_whitespace());
        Ok(is_safe_raw_url(trimmed))
    }

    // -------------------------------------------------------------------------
    // Mutation
    // -------------------------------------------------------------------------

    /// Detaches `node_id` from its parent in the DOM tree.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::Disposed`], [`HtmlError::InvalidDocument`], or
    /// [`HtmlError::InvalidNode`].
    pub fn remove(&mut self, doc_id: DocId, node_id: NodeId) -> Result<(), HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let node = entry.element_ref(node_id)?;
        node.remove_from_parent();
        entry.invalidate_base_cache();
        Ok(())
    }

    /// Replaces `node_id` in its parent with the parsed HTML fragment `html`.
    ///
    /// A node with no parent (for example after [`Self::remove`]) is a WHATWG
    /// DOM no-op: `html` is not parsed and the tree is left unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::TooLarge`] if `html` exceeds the document's
    /// configured `max_bytes` or cumulative mutation byte budget
    /// (`min(2 * max_bytes, MAX_ALLOWED_HTML_BYTES)`), or
    /// [`HtmlError::Disposed`] / [`HtmlError::InvalidDocument`] /
    /// [`HtmlError::InvalidNode`].
    pub fn replace_with(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        html: &str,
    ) -> Result<(), HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        let dom_id = entry.element_ref(node_id)?.id;
        commit_html_mutation(entry, dom_id, html, HtmlInsert::Replace)
    }

    /// Parses `html` as a fragment and appends its nodes as the last children
    /// of `node_id`.
    ///
    /// Table and foreign (SVG/MathML) targets are parsed in that element's
    /// context. `dom_query` 0.30 only exposes parent-context parsing on
    /// `replace_with_html`, and `Document::fragment_with_context` is
    /// crate-private, so table insertion goes through a sentinel plus
    /// `replace_with_html`, and SVG/MathML insertion copies nodes out of a
    /// wrapper document (HTML-01).
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::TooLarge`] if `html` exceeds the document's
    /// configured `max_bytes` or cumulative mutation byte budget
    /// (`min(2 * max_bytes, MAX_ALLOWED_HTML_BYTES)`), or
    /// [`HtmlError::Disposed`] / [`HtmlError::InvalidDocument`] /
    /// [`HtmlError::InvalidNode`].
    pub fn append(&mut self, doc_id: DocId, node_id: NodeId, html: &str) -> Result<(), HtmlError> {
        if html.is_empty() {
            let entry = self.entry(doc_id)?;
            entry.element_ref(node_id)?;
            return Ok(());
        }
        let entry = self.entry_mut(doc_id)?;
        let dom_id = entry.element_ref(node_id)?.id;
        commit_html_mutation(entry, dom_id, html, HtmlInsert::Append)
    }

    /// Parses `html` as a fragment and prepends its nodes as the first children
    /// of `node_id`. See [`Self::append`] for context-sensitive parsing.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::TooLarge`] if `html` exceeds the document's
    /// configured `max_bytes` or cumulative mutation byte budget
    /// (`min(2 * max_bytes, MAX_ALLOWED_HTML_BYTES)`), or
    /// [`HtmlError::Disposed`] / [`HtmlError::InvalidDocument`] /
    /// [`HtmlError::InvalidNode`].
    pub fn prepend(&mut self, doc_id: DocId, node_id: NodeId, html: &str) -> Result<(), HtmlError> {
        if html.is_empty() {
            let entry = self.entry(doc_id)?;
            entry.element_ref(node_id)?;
            return Ok(());
        }
        let entry = self.entry_mut(doc_id)?;
        let dom_id = entry.element_ref(node_id)?.id;
        commit_html_mutation(entry, dom_id, html, HtmlInsert::Prepend)
    }

    /// Replaces the children of `node_id` with a single text node.
    ///
    /// The text is not parsed as HTML (HTML-09). Markup characters are stored
    /// as text and escaped on serialization.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::TooLarge`] when `text` exceeds the mutation budget,
    /// or a handle error.
    pub fn set_text_content(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        text: &str,
    ) -> Result<(), HtmlError> {
        let entry = self.entry_mut(doc_id)?;
        if text.is_empty() {
            let node = entry.element_ref(node_id)?;
            node.remove_children();
            entry.invalidate_base_cache();
            return Ok(());
        }
        let next_bytes = {
            let node = entry.element_ref(node_id)?;
            ensure_text_fits(entry, &node)?;
            entry.validate_mutation(text)?
        };
        {
            let node = entry.element_ref(node_id)?;
            node.set_text(text);
        }
        entry.cumulative_bytes = next_bytes;
        entry.invalidate_base_cache();
        Ok(())
    }

    /// Appends a text node to `node_id` without parsing `text` as HTML.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::TooLarge`] when `text` exceeds the mutation budget,
    /// or a handle error.
    pub fn append_text(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        text: &str,
    ) -> Result<(), HtmlError> {
        self.insert_text(doc_id, node_id, text, false)
    }

    /// Prepends a text node to `node_id` without parsing `text` as HTML.
    ///
    /// # Errors
    ///
    /// Returns [`HtmlError::TooLarge`] when `text` exceeds the mutation budget,
    /// or a handle error.
    pub fn prepend_text(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        text: &str,
    ) -> Result<(), HtmlError> {
        self.insert_text(doc_id, node_id, text, true)
    }

    fn insert_text(
        &mut self,
        doc_id: DocId,
        node_id: NodeId,
        text: &str,
        prepend: bool,
    ) -> Result<(), HtmlError> {
        if text.is_empty() {
            let entry = self.entry(doc_id)?;
            entry.element_ref(node_id)?;
            return Ok(());
        }
        let entry = self.entry_mut(doc_id)?;
        let next_bytes = {
            let node = entry.element_ref(node_id)?;
            ensure_text_fits(entry, &node)?;
            entry.validate_mutation(text)?
        };
        {
            let node = entry.element_ref(node_id)?;
            let text_node = node.tree.new_text(text);
            if prepend {
                node.prepend_child(&text_node);
            } else {
                node.append_child(&text_node);
            }
        }
        entry.cumulative_bytes = next_bytes;
        Ok(())
    }
}

fn validate_max_nodes(max_nodes: Option<usize>) -> Result<usize, HtmlError> {
    let limit = max_nodes.unwrap_or(DEFAULT_MAX_HTML_NODES);
    if limit == 0 {
        return Err(HtmlError::InvalidOption {
            reason: "max_nodes must be greater than zero",
        });
    }
    if limit > MAX_ALLOWED_HTML_NODES {
        return Err(HtmlError::InvalidOption {
            reason: "max_nodes exceeds MAX_ALLOWED_HTML_NODES (8000000)",
        });
    }
    Ok(limit)
}

fn validate_max_query_results(max_query_results: Option<usize>) -> Result<usize, HtmlError> {
    let limit = max_query_results.unwrap_or(MAX_QUERY_RESULTS);
    if limit == 0 {
        return Err(HtmlError::InvalidOption {
            reason: "max_query_results must be greater than zero",
        });
    }
    if limit > MAX_QUERY_RESULTS {
        return Err(HtmlError::InvalidOption {
            reason: "max_query_results exceeds MAX_QUERY_RESULTS (1000000)",
        });
    }
    Ok(limit)
}

fn query_cap(entry: &HtmlDocumentEntry) -> usize {
    entry.max_query_results.min(entry.max_nodes)
}

fn too_many_results(_count: usize, limit: usize) -> HtmlError {
    HtmlError::TooManyResults { limit }
}

fn validate_max_depth(max_depth: Option<usize>) -> Result<usize, HtmlError> {
    let limit = max_depth.unwrap_or(DEFAULT_MAX_HTML_DEPTH);
    if limit == 0 {
        return Err(HtmlError::InvalidOption {
            reason: "max_depth must be greater than zero",
        });
    }
    if limit > MAX_ALLOWED_HTML_DEPTH {
        return Err(HtmlError::InvalidOption {
            reason: "max_depth exceeds MAX_ALLOWED_HTML_DEPTH (4096)",
        });
    }
    Ok(limit)
}

/// Exact maximum element nesting depth of a parsed document (iterative).
fn document_max_depth(doc: &Document) -> usize {
    subtree_max_depth(&doc.root())
}

fn push_depth_children<'a>(
    stack: &mut Vec<(NodeRef<'a>, usize)>,
    node: &NodeRef<'a>,
    depth: usize,
) {
    if let Some(el) = node.element_ref()
        && let Some(contents) = el.template_contents
    {
        stack.push((NodeRef::new(contents, node.tree), depth + 1));
    }
    for child in node.children_it(false) {
        stack.push((child, depth + 1));
    }
}

fn validate_max_bytes(max_bytes: Option<usize>) -> Result<usize, HtmlError> {
    let limit = max_bytes.unwrap_or(DEFAULT_MAX_HTML_BYTES);
    if limit == 0 {
        return Err(HtmlError::InvalidOption {
            reason: "max_bytes must be greater than zero",
        });
    }
    if limit > MAX_ALLOWED_HTML_BYTES {
        return Err(HtmlError::InvalidOption {
            reason: "max_bytes exceeds MAX_ALLOWED_HTML_BYTES (64 MiB)",
        });
    }
    Ok(limit)
}

const MAX_SELECTOR_PREVIEW_CHARS: usize = 128;

const SELECTOR_ERROR_REASONS: &[(&str, &str)] = &[
    ("EmptySelector", "empty selector"),
    ("DanglingCombinator", "dangling combinator"),
    ("NonCompoundSelector", "expected a compound selector"),
    (
        "NoQualifiedNameInAttributeSelector",
        "missing attribute name in attribute selector",
    ),
    (
        "UnexpectedTokenInAttributeSelector",
        "unexpected token in attribute selector",
    ),
    ("ExpectedBarInAttr", "expected '|' in attribute selector"),
    ("BadValueInAttr", "invalid attribute value in selector"),
    (
        "InvalidQualNameInAttr",
        "invalid qualified attribute name in selector",
    ),
    (
        "PseudoElementExpectedColon",
        "expected ':' for pseudo-element",
    ),
    (
        "PseudoElementExpectedIdent",
        "expected identifier for pseudo-element",
    ),
    ("NoIdentForPseudo", "missing identifier after ':'"),
    (
        "UnsupportedPseudoClassOrElement",
        "unsupported pseudo-class or pseudo-element",
    ),
    ("UnexpectedIdent", "unexpected identifier"),
    ("ExpectedNamespace", "expected namespace"),
    (
        "ExplicitNamespaceUnexpectedToken",
        "unexpected token in namespace",
    ),
    ("ClassNeedsIdent", "expected class name after '.'"),
    (
        "NonPseudoElementAfterSlotted",
        "expected pseudo-element after ::slotted()",
    ),
    (
        "InvalidPseudoElementAfterSlotted",
        "invalid pseudo-element after ::slotted()",
    ),
    (
        "InvalidPseudoElementInsideWhere",
        "pseudo-element is not allowed inside :where()",
    ),
    ("InvalidState", "invalid selector state"),
    ("UnexpectedToken", "unexpected token"),
    ("EndOfInput", "unexpected end of input"),
    ("AtRuleInvalid", "invalid @-rule"),
    ("AtRuleBodyInvalid", "invalid @-rule body"),
    ("QualifiedRuleInvalid", "invalid qualified rule"),
    ("TooManyNestedBlocks", "too many nested blocks"),
];

fn truncate_selector_preview(selector: &str) -> String {
    let mut chars = selector.chars();
    let preview: String = chars.by_ref().take(MAX_SELECTOR_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{preview}...")
    } else {
        preview
    }
}

fn format_selector_error_reason(selector: &str, err_debug: &str) -> String {
    if selector.trim().is_empty() {
        return "selector must not be empty".to_owned();
    }
    let variant = err_debug
        .split("Custom(")
        .nth(1)
        .or_else(|| err_debug.split("Basic(").nth(1))
        .and_then(|rest| rest.split(['(', ')']).next())
        .map(str::trim);
    if let Some(name) = variant
        && let Some((_, msg)) = SELECTOR_ERROR_REASONS.iter().find(|(k, _)| *k == name)
    {
        return (*msg).to_owned();
    }
    "invalid CSS selector syntax".to_owned()
}

fn parse_selector(selector: &str) -> Result<Matcher, HtmlError> {
    Matcher::new(selector).map_err(|err| {
        let debug = format!("{err:?}");
        HtmlError::InvalidSelector {
            selector: truncate_selector_preview(selector),
            reason: format_selector_error_reason(selector, &debug),
        }
    })
}

fn resolve_scope(
    entry: &HtmlDocumentEntry,
    scope_node: Option<NodeId>,
) -> Result<Option<NodeRef<'_>>, HtmlError> {
    match scope_node {
        Some(node_id) => entry.element_ref(node_id).map(Some),
        None => Ok(entry.query_root()),
    }
}

fn find_descendant_matches(
    root: NodeRef<'_>,
    matcher: &Matcher,
    stop_after_first: bool,
    cap: usize,
) -> Result<Vec<DomNodeId>, HtmlError> {
    let mut matched = Vec::new();
    for node in root.descendants_it() {
        if node.is_match(matcher) {
            if !stop_after_first && matched.len() == cap {
                return Err(too_many_results(cap.saturating_add(1), cap));
            }
            matched.push(node.id);
            if stop_after_first {
                break;
            }
        }
    }
    Ok(matched)
}

fn attr_qualified_name(attr: &dom_query::Attr) -> String {
    match &attr.name.prefix {
        Some(prefix) => format!("{}:{}", &**prefix, &*attr.name.local),
        None => (*attr.name.local).to_owned(),
    }
}

fn attr_matches_name(attr: &dom_query::Attr, name: &str, ignore_ascii_case: bool) -> bool {
    let eq = if ignore_ascii_case {
        str::eq_ignore_ascii_case
    } else {
        |a: &str, b: &str| a == b
    };
    match &attr.name.prefix {
        Some(prefix) => {
            let Some((p, local)) = name.split_once(':') else {
                return false;
            };
            eq(prefix, p) && eq(&attr.name.local, local)
        }
        None => eq(&attr.name.local, name),
    }
}

fn get_attr_ci(node: &NodeRef<'_>, name: &str) -> Option<String> {
    let el = node.element_ref()?;
    let ignore_case = is_html_element(&el);
    el.attrs
        .iter()
        .find(|a| attr_matches_name(a, name, ignore_case))
        .map(|a| a.value.as_ref().to_owned())
}

fn collapse_ascii_whitespace(raw: &str) -> String {
    raw.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

fn dedup_tokens(raw: &str) -> Vec<String> {
    // HTML-02: first-seen order, O(n) rather than a linear scan per token.
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for tok in raw.split_ascii_whitespace() {
        if seen.insert(tok) {
            out.push(tok.to_owned());
        }
    }
    out
}

#[derive(Clone, Copy)]
enum HtmlInsert {
    Append,
    Prepend,
    Replace,
}

fn is_virtual_root(node: &NodeRef<'_>) -> bool {
    use dom_query::NodeData;
    node.query(|inner| matches!(inner.data, NodeData::Document | NodeData::Fragment))
        .unwrap_or(false)
}

/// Element depth of `node`, matching [`subtree_max_depth`] on attached and
/// detached trees. Document and fragment roots count as 0.
fn element_depth(node: &NodeRef<'_>) -> usize {
    if is_virtual_root(node) || !node.is_element() {
        return node
            .ancestors(None)
            .iter()
            .filter(|ancestor| ancestor.is_element())
            .count();
    }
    node.ancestors(None)
        .iter()
        .filter(|ancestor| ancestor.is_element())
        .count()
        .saturating_add(1)
}

/// [`subtree_max_depth`] plus element ancestors it does not count.
fn rooted_subtree_depth(node: &NodeRef<'_>) -> usize {
    let local = subtree_max_depth(node);
    if is_virtual_root(node) {
        return local;
    }
    node.ancestors(None)
        .iter()
        .filter(|ancestor| ancestor.is_element())
        .count()
        .saturating_add(local)
}

fn connected_root<'a>(node: &NodeRef<'a>) -> NodeRef<'a> {
    let mut current = *node;
    while let Some(parent) = current.parent() {
        current = parent;
    }
    current
}

/// Maximum nesting depth from `node`, including `<template>` contents.
///
/// A document or fragment root is virtual and is not counted, matching
/// [`document_max_depth`]. An element root counts as depth 1.
fn subtree_max_depth(node: &NodeRef<'_>) -> usize {
    use dom_query::NodeData;
    let virtual_root = node
        .query(|inner| matches!(inner.data, NodeData::Document | NodeData::Fragment))
        .unwrap_or(false);
    if virtual_root {
        let mut max_depth = 0usize;
        let mut stack: Vec<(NodeRef<'_>, usize)> =
            node.children_it(false).map(|child| (child, 1)).collect();
        while let Some((current, depth)) = stack.pop() {
            max_depth = max_depth.max(depth);
            push_depth_children(&mut stack, &current, depth);
        }
        return max_depth;
    }
    let mut max_depth = 1usize;
    let mut stack = vec![(*node, 1usize)];
    while let Some((current, depth)) = stack.pop() {
        max_depth = max_depth.max(depth);
        push_depth_children(&mut stack, &current, depth);
    }
    max_depth
}

fn ensure_text_fits(entry: &HtmlDocumentEntry, node: &NodeRef<'_>) -> Result<(), HtmlError> {
    let depth = element_depth(node).saturating_add(1);
    if depth > entry.max_depth {
        return Err(HtmlError::TooLarge {
            bytes: depth,
            limit: entry.max_depth,
        });
    }
    let nodes = entry.doc.tree.len().saturating_add(1);
    if nodes > entry.max_nodes {
        return Err(HtmlError::TooLarge {
            bytes: nodes,
            limit: entry.max_nodes,
        });
    }
    Ok(())
}

/// Depth of the document root and of every connected root the mutation can
/// reach.
///
/// [`Document::root`] does not include a subtree detached by `remove()`.
/// Walking `target.parent()` up to that node's connected root, and the
/// connected root captured before the mutation (where `replace_with_html`
/// inserts), measures those trees as well. Both must stay within `max_depth`.
fn enforced_mutation_depth(doc: &Document, target: DomNodeId, anchor: DomNodeId) -> usize {
    let document = rooted_subtree_depth(&doc.root());
    let node = NodeRef::new(target, &doc.tree);
    let connected = connected_root(&node);
    let target_depth = rooted_subtree_depth(&connected);
    let anchor_depth = rooted_subtree_depth(&NodeRef::new(anchor, &doc.tree));
    document.max(target_depth).max(anchor_depth)
}

/// Post-mutation node count and depth of `html` in a clone of the target document.
///
/// A synthetic `<svg>`, `<math>`, `<body>`, or standalone table wrapper can
/// drop or rewrite foreign and table context (foreignObject, annotation-xml,
/// tbody/tr/colgroup) and undercount relative to the committed mutation.
/// Measuring a clone after the same `insert_html` / `replace_with_html` path
/// includes that ancestor chain, so the preflight cannot undercount. The
/// depth is the max of the document root and the mutated target's connected
/// root, so a detached `remove()` + `append` cannot hide a deep tree.
fn measure_mutation(
    doc: &Document,
    dom_id: DomNodeId,
    html: &str,
    kind: HtmlInsert,
) -> (usize, usize) {
    let trial = doc.clone();
    let anchor = {
        let node = NodeRef::new(dom_id, &trial.tree);
        connected_root(&node).id
    };
    {
        let node = NodeRef::new(dom_id, &trial.tree);
        match kind {
            HtmlInsert::Append => insert_html(&node, html, false),
            HtmlInsert::Prepend => insert_html(&node, html, true),
            // Parentless `replaceWith` is a DOM no-op. Parsing here would
            // allocate orphans in the trial arena outside every measured root.
            HtmlInsert::Replace if node.parent().is_some() => node.replace_with_html(html),
            HtmlInsert::Replace => {}
        }
    }
    (
        trial.tree.len(),
        enforced_mutation_depth(&trial, dom_id, anchor),
    )
}

fn commit_html_mutation(
    entry: &mut HtmlDocumentEntry,
    dom_id: DomNodeId,
    html: &str,
    kind: HtmlInsert,
) -> Result<(), HtmlError> {
    if matches!(kind, HtmlInsert::Replace)
        && NodeRef::new(dom_id, &entry.doc.tree).parent().is_none()
    {
        // WHATWG DOM: `ChildNode.replaceWith` on a parentless node returns
        // without converting `html`. Do not parse it into this arena.
        return Ok(());
    }
    let next_bytes = entry.validate_mutation(html)?;
    {
        let node = NodeRef::new(dom_id, &entry.doc.tree);
        let connected = connected_root(&node);
        let context = if matches!(kind, HtmlInsert::Replace) {
            node.parent()
                .filter(|parent| parent.is_element())
                .unwrap_or(node)
        } else {
            node
        };
        let base_depth = element_depth(&context);
        // `replaceWith` inserts at the replaced node's depth, which is the
        // parent's depth plus the fragment. Do not add another level — that
        // rejects a replacement that still fits under `max_depth`.
        let insert_depth = if matches!(kind, HtmlInsert::Replace) {
            base_depth
        } else {
            element_depth(&node).saturating_add(1)
        };
        if rooted_subtree_depth(&connected) > entry.max_depth || insert_depth > entry.max_depth {
            return Err(HtmlError::TooLarge {
                bytes: insert_depth,
                limit: entry.max_depth,
            });
        }
        if !html.is_empty() {
            let (projected_nodes, projected_depth) =
                measure_mutation(&entry.doc, dom_id, html, kind);
            if projected_nodes > entry.max_nodes {
                return Err(HtmlError::TooLarge {
                    bytes: projected_nodes,
                    limit: entry.max_nodes,
                });
            }
            if projected_depth > entry.max_depth {
                return Err(HtmlError::TooLarge {
                    bytes: projected_depth,
                    limit: entry.max_depth,
                });
            }
        }
    }
    let trial = entry.doc.clone();
    let anchor = {
        let node = NodeRef::new(dom_id, &trial.tree);
        connected_root(&node).id
    };
    {
        let node = NodeRef::new(dom_id, &trial.tree);
        match kind {
            HtmlInsert::Append => insert_html(&node, html, false),
            HtmlInsert::Prepend => insert_html(&node, html, true),
            HtmlInsert::Replace if node.parent().is_none() => {}
            HtmlInsert::Replace => {
                if html.is_empty() {
                    node.remove_from_parent();
                } else {
                    node.replace_with_html(html);
                }
            }
        }
    }
    let nodes = trial.tree.len();
    if nodes > entry.max_nodes {
        return Err(HtmlError::TooLarge {
            bytes: nodes,
            limit: entry.max_nodes,
        });
    }
    // Document root and the mutated target's connected root. A table foster
    // parent can land nodes above the insertion parent, and `remove()` leaves
    // a detached subtree that `trial.root()` does not walk.
    let depth = enforced_mutation_depth(&trial, dom_id, anchor);
    if depth > entry.max_depth {
        return Err(HtmlError::TooLarge {
            bytes: depth,
            limit: entry.max_depth,
        });
    }
    entry.doc = trial;
    entry.cumulative_bytes = next_bytes;
    entry.invalidate_base_cache();
    Ok(())
}

struct HtmlCap {
    buf: Vec<u8>,
    limit: usize,
}

impl HtmlCap {
    fn push(&mut self, bytes: &[u8]) -> Result<(), HtmlError> {
        let next = self.buf.len().saturating_add(bytes.len());
        if next > self.limit {
            return Err(HtmlError::TooLarge {
                bytes: next,
                limit: self.limit,
            });
        }
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    fn push_str(&mut self, text: &str) -> Result<(), HtmlError> {
        self.push(text.as_bytes())
    }
}

/// Serializes `node` into a buffer capped at [`MAX_HTML_OUTPUT_BYTES`].
///
/// The walk writes each node as it is visited and returns
/// [`HtmlError::TooLarge`] as soon as the next chunk would exceed the cap,
/// instead of building an unbounded string and checking afterwards.
fn serialize_html(node: NodeRef<'_>, include_node: bool) -> Result<String, HtmlError> {
    serialize_html_raw(node, include_node, false)
}

fn serialize_html_raw(
    node: NodeRef<'_>,
    include_node: bool,
    raw_text: bool,
) -> Result<String, HtmlError> {
    let mut buf = HtmlCap {
        buf: Vec::new(),
        limit: MAX_HTML_OUTPUT_BYTES,
    };
    write_html_node(&node, include_node, raw_text, &mut buf)?;
    String::from_utf8(buf.buf).map_err(|_| HtmlError::TooLarge {
        bytes: MAX_HTML_OUTPUT_BYTES.saturating_add(1),
        limit: MAX_HTML_OUTPUT_BYTES,
    })
}

enum Written {
    Transparent,
    Leaf,
    Element {
        void: bool,
        child_raw: bool,
        template: Option<DomNodeId>,
        include_node: bool,
    },
}

fn write_html_node(
    node: &NodeRef<'_>,
    include_node: bool,
    raw_text: bool,
    buf: &mut HtmlCap,
) -> Result<(), HtmlError> {
    use dom_query::NodeData;
    let written = node
        .query(|inner| -> Result<Written, HtmlError> {
            match &inner.data {
                NodeData::Document | NodeData::Fragment => Ok(Written::Transparent),
                NodeData::Text { contents } => {
                    if include_node {
                        if raw_text {
                            buf.push_str(contents)?;
                        } else {
                            write_escaped(buf, contents, false)?;
                        }
                    }
                    Ok(Written::Leaf)
                }
                NodeData::Comment { contents } => {
                    if include_node {
                        buf.push_str("<!--")?;
                        buf.push_str(contents)?;
                        buf.push_str("-->")?;
                    }
                    Ok(Written::Leaf)
                }
                NodeData::Doctype { name, .. } => {
                    if include_node {
                        buf.push_str("<!DOCTYPE ")?;
                        buf.push_str(name)?;
                        buf.push_str(">")?;
                    }
                    Ok(Written::Leaf)
                }
                NodeData::ProcessingInstruction { target, contents } => {
                    if include_node {
                        buf.push_str("<?")?;
                        buf.push_str(target)?;
                        buf.push_str(" ")?;
                        buf.push_str(contents)?;
                        buf.push_str(">")?;
                    }
                    Ok(Written::Leaf)
                }
                NodeData::Element(el) => {
                    let html_ns = &*el.name.ns == HTML_NAMESPACE;
                    let void = html_ns && is_void_element(&el.name.local);
                    let child_raw = html_ns && is_raw_text_element(&el.name.local);
                    if include_node {
                        buf.push_str("<")?;
                        buf.push_str(&el.name.local)?;
                        for attr in &el.attrs {
                            buf.push_str(" ")?;
                            buf.push_str(attr_prefix(&attr.name.ns, &attr.name.local))?;
                            buf.push_str(&attr.name.local)?;
                            buf.push_str("=\"")?;
                            write_escaped(buf, &attr.value, true)?;
                            buf.push_str("\"")?;
                        }
                        buf.push_str(">")?;
                    }
                    Ok(Written::Element {
                        void,
                        child_raw,
                        template: el.template_contents,
                        include_node,
                    })
                }
            }
        })
        .transpose()?;
    match written {
        None | Some(Written::Leaf) => Ok(()),
        Some(Written::Transparent) => write_children(node, raw_text, buf),
        Some(Written::Element {
            void,
            child_raw,
            template,
            include_node,
        }) => {
            if !include_node {
                return write_children(node, raw_text, buf);
            }
            if !void {
                if let Some(contents) = template {
                    let frag = NodeRef::new(contents, node.tree);
                    write_html_node(&frag, true, child_raw, buf)?;
                }
                write_children(node, child_raw, buf)?;
                node.query(|inner| -> Result<(), HtmlError> {
                    if let NodeData::Element(el) = &inner.data {
                        buf.push_str("</")?;
                        buf.push_str(&el.name.local)?;
                        buf.push_str(">")?;
                    }
                    Ok(())
                })
                .transpose()?;
            }
            Ok(())
        }
    }
}

fn write_children(node: &NodeRef<'_>, raw_text: bool, buf: &mut HtmlCap) -> Result<(), HtmlError> {
    let mut child = node.first_child();
    while let Some(current) = child {
        let next = current.next_sibling();
        write_html_node(&current, true, raw_text, buf)?;
        child = next;
    }
    Ok(())
}

fn attr_prefix(ns: &str, local: &str) -> &'static str {
    if ns.is_empty() {
        ""
    } else if ns == "http://www.w3.org/XML/1998/namespace" {
        "xml:"
    } else if ns == "http://www.w3.org/2000/xmlns/" {
        if local == "xmlns" { "" } else { "xmlns:" }
    } else if ns == "http://www.w3.org/1999/xlink" {
        "xlink:"
    } else {
        "unknown_namespace:"
    }
}

fn is_void_element(local: &str) -> bool {
    matches!(
        local,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw_text_element(local: &str) -> bool {
    matches!(
        local,
        "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext" | "noscript"
    )
}

fn write_escaped(buf: &mut HtmlCap, text: &str, attr_mode: bool) -> Result<(), HtmlError> {
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let replacement = match bytes[index] {
            b'&' => Some("&amp;"),
            b'<' => Some("&lt;"),
            b'>' => Some("&gt;"),
            b'"' if attr_mode => Some("&quot;"),
            0xC2 if bytes.get(index + 1) == Some(&0xA0) => {
                if index > start {
                    buf.push(&bytes[start..index])?;
                }
                buf.push_str("&nbsp;")?;
                index += 2;
                start = index;
                continue;
            }
            _ => None,
        };
        if let Some(replacement) = replacement {
            if index > start {
                buf.push(&bytes[start..index])?;
            }
            buf.push_str(replacement)?;
            index += 1;
            start = index;
        } else {
            index += 1;
        }
    }
    if start < bytes.len() {
        buf.push(&bytes[start..])?;
    }
    Ok(())
}

fn is_safe_resolved_url(url: &str) -> bool {
    Url::parse(url)
        .is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https" | "mailto" | "tel"))
}

fn is_safe_raw_url(trimmed: &str) -> bool {
    let mut colon = None;
    for (idx, ch) in trimmed.char_indices() {
        match ch {
            ':' => {
                colon = Some(idx);
                break;
            }
            '/' | '?' | '#' => return true,
            _ => {}
        }
    }
    let Some(colon) = colon else {
        return true;
    };
    let scheme = &trimmed[..colon];
    if scheme.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return false;
    }
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "mailto" | "tel"
    )
}

fn is_table_context_name(local: &str) -> bool {
    matches!(
        local,
        "table" | "caption" | "colgroup" | "col" | "tbody" | "thead" | "tfoot" | "tr" | "td" | "th"
    )
}

fn is_safe_wrapper_name(local: &str) -> bool {
    !local.is_empty()
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Inserts `html` as children of `node`, parsing table and foreign fragments
/// in the target's context rather than the body context `append_html` uses.
fn insert_html(node: &NodeRef<'_>, html: &str, prepend: bool) {
    if html.is_empty() {
        return;
    }
    let Some(el) = node.element_ref() else {
        insert_html_body(node, html, prepend);
        return;
    };
    let local = el.name.local.to_string();
    let ns = el.name.ns.to_string();
    drop(el);
    if ns == HTML_NAMESPACE && is_table_context_name(&local) {
        insert_via_parent_context(node, html, prepend);
        return;
    }
    if (ns == SVG_NAMESPACE || ns == MATHML_NAMESPACE) && is_safe_wrapper_name(&local) {
        insert_via_foreign_wrapper(node, &local, &ns, html, prepend);
        return;
    }
    insert_html_body(node, html, prepend);
}

fn insert_html_body(node: &NodeRef<'_>, html: &str, prepend: bool) {
    if prepend {
        node.prepend_html(html);
    } else {
        node.append_html(html);
    }
}

fn insert_via_parent_context(node: &NodeRef<'_>, html: &str, prepend: bool) {
    let marker = node.tree.new_element("span");
    marker.set_attr(INSERT_SENTINEL_ATTR, "1");
    let marker_id = marker.id;
    if prepend {
        node.prepend_child(&marker);
    } else {
        node.append_child(&marker);
    }
    NodeRef::new(marker_id, node.tree).replace_with_html(html);
}

fn foreign_context_attrs(node: &NodeRef<'_>) -> String {
    let Some(el) = node.element_ref() else {
        return String::new();
    };
    let mut out = String::new();
    for attr in &el.attrs {
        let name = attr_qualified_name(attr);
        if name.eq_ignore_ascii_case("xmlns")
            || name.eq_ignore_ascii_case(INSERT_SENTINEL_ATTR)
            || name.starts_with("xmlns:")
        {
            continue;
        }
        out.push(' ');
        out.push_str(&name);
        out.push_str("=\"");
        for ch in attr.value.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '"' => out.push_str("&quot;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                _ => out.push(ch),
            }
        }
        out.push('"');
    }
    out
}

fn insert_via_foreign_wrapper(
    node: &NodeRef<'_>,
    local: &str,
    ns: &str,
    html: &str,
    prepend: bool,
) {
    let (open, close, root_name) = if ns == SVG_NAMESPACE {
        (
            "<svg xmlns=\"http://www.w3.org/2000/svg\">",
            "</svg>",
            "svg",
        )
    } else {
        (
            "<math xmlns=\"http://www.w3.org/1998/Math/MathML\">",
            "</math>",
            "math",
        )
    };
    let is_root = local.eq_ignore_ascii_case(root_name);
    let copied_attrs = foreign_context_attrs(node);
    let source = if is_root {
        format!(
            "<{root_name}{copied_attrs} xmlns=\"{}\">{html}</{root_name}>",
            if ns == SVG_NAMESPACE {
                SVG_NAMESPACE
            } else {
                MATHML_NAMESPACE
            }
        )
    } else {
        format!("{open}<{local}{copied_attrs} {INSERT_SENTINEL_ATTR}=\"1\">{html}</{local}>{close}")
    };
    let doc = Document::from(source);
    let host = if is_root {
        doc.select(root_name).nodes().first().copied()
    } else {
        find_sentinel(doc.root())
    };
    let Some(host) = host else {
        insert_html_body(node, html, prepend);
        return;
    };
    let Some(first) = host.first_child() else {
        return;
    };
    let copied = Selection::from(first);
    let target = Selection::from(*node);
    if prepend {
        target.prepend_selection(&copied);
    } else {
        target.append_selection(&copied);
    }
}

fn find_sentinel(node: NodeRef<'_>) -> Option<NodeRef<'_>> {
    if node.element_ref().is_some_and(|el| {
        el.attrs
            .iter()
            .any(|attr| attr.name.prefix.is_none() && &*attr.name.local == INSERT_SENTINEL_ATTR)
    }) {
        return Some(node);
    }
    for child in node.children() {
        if let Some(found) = find_sentinel(child) {
            return Some(found);
        }
    }
    None
}

fn validate_class_token(token: &str) -> Result<(), HtmlError> {
    if token.is_empty() {
        return Err(HtmlError::InvalidOption {
            reason: "classList token must not be empty",
        });
    }
    if token.chars().any(|c| c.is_ascii_whitespace()) {
        return Err(HtmlError::InvalidOption {
            reason: "classList token must not contain whitespace",
        });
    }
    Ok(())
}

fn validate_attr_name(name: &str) -> Result<(), HtmlError> {
    if name.is_empty() {
        return Err(HtmlError::InvalidAttribute {
            reason: "attribute name must not be empty",
        });
    }
    if name.chars().any(|c| {
        c.is_ascii_whitespace()
            || matches!(c, '\0' | '"' | '\'' | '>' | '<' | '/' | '=')
            || c.is_control()
    }) {
        return Err(HtmlError::InvalidAttribute {
            reason: "attribute name contains invalid characters",
        });
    }
    Ok(())
}

/// Converts a `data-*` attribute name to a `dataset` camelCase key per HTML §3.2.6.6.
fn attr_to_dataset_key(attr_name: &str) -> Option<String> {
    let rest = attr_name.strip_prefix("data-")?;
    if rest.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let mut out = String::with_capacity(rest.len());
    let mut chars = rest.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '-'
            && let Some(&next) = chars.peek()
            && next.is_ascii_lowercase()
        {
            chars.next();
            out.push(next.to_ascii_uppercase());
            continue;
        }
        out.push(ch);
    }
    Some(out)
}

/// Converts a `dataset` camelCase key to a `data-*` attribute name per HTML §3.2.6.6.
fn dataset_key_to_attr(key: &str) -> Result<String, HtmlError> {
    let mut prev_hyphen = false;
    let mut out = String::with_capacity(5 + key.len());
    out.push_str("data-");
    for ch in key.chars() {
        if prev_hyphen && ch.is_ascii_lowercase() {
            return Err(HtmlError::InvalidAttribute {
                reason: "dataset key must not contain '-' followed by an ASCII lowercase letter",
            });
        }
        prev_hyphen = ch == '-';
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    validate_attr_name(&out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_replace_with_is_dom_noop() {
        let mut store = HtmlStore::new();
        let doc = store
            .parse(
                "<div id=\"host\"><span id=\"gone\">x</span></div>",
                ParseOptions::default(),
            )
            .unwrap();
        let gone = store.get_element_by_id(doc, "gone").unwrap().unwrap();
        store.remove(doc, gone).unwrap();
        let before = store.documents.get(&doc).unwrap().doc.tree.len();
        let deep_html = format!("<div>{}</div>", "<div>".repeat(8) + &"</div>".repeat(8));
        store.replace_with(doc, gone, &deep_html).unwrap();
        assert_eq!(store.documents.get(&doc).unwrap().doc.tree.len(), before);
    }
}
