//! Pure, zero-I/O dotenv parsing, document editing, and serialization core for
//! `vael:dotenv`.
//!
//! Wraps [`neotales_dotenv`] with zero filesystem or process I/O and adds
//! source-order-preserving key removal while retaining original [`source`](DotenvDocument::source)
//! text, blank lines, comments, inline comments, quoting styles, and `export`
//! prefixes.

use std::collections::{HashMap, HashSet};
use std::fmt;

use neotales_dotenv::{Node, QuoteStyle, Span};

/// Canonical module specifier for `vael:dotenv`.
pub const SPECIFIER: &str = "vael:dotenv";

/// One-based source span inside a dotenv document.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DotenvSpan {
    /// First source line covered by the node (1-based; 0 if added programmatically).
    pub line: u32,
    /// First source column covered by the node (1-based; 0 if added programmatically).
    pub column: u32,
    /// Last source line covered by the node (1-based; 0 if added programmatically).
    pub end_line: u32,
    /// Source column one past the last covered character (1-based exclusive end;
    /// 0 if added programmatically).
    pub end_column: u32,
}

impl From<Span> for DotenvSpan {
    fn from(span: Span) -> Self {
        // neotales-dotenv 0.1 renamed `line`/`column` to
        // `start_line`/`start_column` and widened the fields to `usize`
        // (saturating at `u32::MAX`); the public `DotenvSpan` shape is
        // unchanged, so narrow with saturation.
        Self {
            line: u32::try_from(span.start_line).unwrap_or(u32::MAX),
            column: u32::try_from(span.start_column).unwrap_or(u32::MAX),
            end_line: u32::try_from(span.end_line).unwrap_or(u32::MAX),
            end_column: u32::try_from(span.end_column).unwrap_or(u32::MAX),
        }
    }
}

/// Quoting syntax used by a dotenv assignment value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DotenvQuoteStyle {
    /// Unquoted value.
    Unquoted,
    /// Single-quoted (`'...'`) value.
    Single,
    /// Double-quoted (`"..."`) value.
    Double,
    /// Backtick-delimited raw (`` `...` ``) value.
    Raw,
}

impl DotenvQuoteStyle {
    /// Returns the lowercase canonical string label for this quote style.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unquoted => "unquoted",
            Self::Single => "single",
            Self::Double => "double",
            Self::Raw => "raw",
        }
    }
}

impl From<QuoteStyle> for DotenvQuoteStyle {
    fn from(q: QuoteStyle) -> Self {
        // `QuoteStyle` is `#[non_exhaustive]` in neotales-dotenv 0.1; any
        // future style degrades to `Unquoted` rather than failing to compile.
        match q {
            QuoteStyle::Unquoted => Self::Unquoted,
            QuoteStyle::Single => Self::Single,
            QuoteStyle::Double => Self::Double,
            QuoteStyle::Raw => Self::Raw,
            _ => Self::Unquoted,
        }
    }
}

/// Error returned when a key is not a valid environment variable name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DotenvKeyError {
    /// Rejected key.
    pub key: String,
}

impl fmt::Display for DotenvKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} is not a valid environment variable name", self.key)
    }
}

impl std::error::Error for DotenvKeyError {}

/// Returns whether `key` is a valid dotenv/environment variable name
/// (`[A-Za-z_][A-Za-z0-9_]*`).
#[must_use]
pub fn is_valid_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn validate_key(key: &str) -> Result<(), DotenvKeyError> {
    if is_valid_key(key) {
        Ok(())
    } else {
        Err(DotenvKeyError {
            key: key.to_owned(),
        })
    }
}

/// One element of a [`DotenvDocument`] in source order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DotenvNode {
    /// Blank source line.
    Blank {
        /// Source span.
        span: DotenvSpan,
    },
    /// Full-line `# ...` comment.
    Comment {
        /// Comment text without its leading `#`.
        text: String,
        /// Source span.
        span: DotenvSpan,
    },
    /// Environment variable assignment.
    Assignment {
        /// Whether the line has an `export` prefix.
        exported: bool,
        /// Assignment key.
        key: String,
        /// Decoded assignment value.
        value: String,
        /// Quoting style used in the source or builder.
        quote: DotenvQuoteStyle,
        /// Optional trailing `# ...` inline comment without its leading `#`.
        inline_comment: Option<String>,
        /// Source span.
        span: DotenvSpan,
    },
    /// Line(s) that could not be parsed as a valid assignment.
    Invalid {
        /// Offending source text.
        text: String,
        /// Human-readable parse error description.
        message: String,
        /// Source span.
        span: DotenvSpan,
    },
}

impl From<Node<'_>> for DotenvNode {
    fn from(node: Node<'_>) -> Self {
        // neotales-dotenv 0.1 nodes are borrowed views (`Node<'a>`) with
        // accessor-only `Assignment` fields; `Invalid` now carries a
        // `ParseDiagnostic` whose `kind` renders the same message text the
        // alpha stored inline. `Node` is `#[non_exhaustive]`, so future
        // variants degrade to a blank node carrying the node span.
        match node {
            Node::Blank { span } => Self::Blank { span: span.into() },
            Node::Comment { text, span } => Self::Comment {
                text: text.to_owned(),
                span: span.into(),
            },
            Node::Assignment(a) => Self::Assignment {
                exported: a.exported(),
                key: a.key().to_owned(),
                value: a.value().to_owned(),
                quote: a.quote().into(),
                inline_comment: a.inline_comment().map(str::to_owned),
                span: a.span().into(),
            },
            Node::Invalid(diagnostic) => Self::Invalid {
                text: diagnostic.source().to_owned(),
                message: diagnostic.kind().to_string(),
                span: diagnostic.span().into(),
            },
            other => Self::Blank {
                span: other.span().into(),
            },
        }
    }
}

/// First recoverable parse error recorded in a [`DotenvDocument`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DotenvInvalid {
    /// Description of what failed to parse.
    pub message: String,
    /// Source span of the invalid element.
    pub span: DotenvSpan,
}

/// Source-preserving dotenv document supporting ordered node inspection,
/// programmatic construction, key edits, removal, and serialization.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DotenvDocument {
    original_source: String,
    nodes: Vec<DotenvNode>,
    /// Indices of every assignment node for each key.
    index: HashMap<String, Vec<usize>>,
    trailing_newline: bool,
}

impl DotenvDocument {
    /// Resident size of one [`DotenvNode`] slot, excluding string heaps counted separately.
    const NODE_OVERHEAD: usize = std::mem::size_of::<DotenvNode>();
    /// Index-map bucket cost on 64-bit hashbrown: entry size at a 7/8 load factor plus a control byte.
    const INDEX_OVERHEAD: usize = std::mem::size_of::<(String, Vec<usize>)>()
        .saturating_mul(8)
        .saturating_div(7)
        .saturating_add(1);
    /// `Vec::push` never allocates fewer than this many slots for a `DotenvNode`
    /// (`1 < size_of <= 1024`). A one-slot `reserve_exact` still jumps here on the next push.
    const MIN_NODE_CAP: usize = 4;
    /// Largest small-table `HashMap::capacity()` (8 buckets, one slot empty).
    /// `1 * 2` rounded up is 2, which is below the first real table.
    const MIN_INDEX_CAP: usize = 7;
    /// First `push` into an empty `Vec<usize>` (the per-key index) allocates this many slots.
    const MIN_USIZE_VEC_CAP: usize = 4;
}

const _: () =
    assert!(std::mem::size_of::<DotenvNode>() > 1 && std::mem::size_of::<DotenvNode>() <= 1024);
const _: () = assert!(std::mem::size_of::<usize>() > 1 && std::mem::size_of::<usize>() <= 1024);

impl DotenvDocument {
    /// Creates an empty dotenv document.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses `content` into a [`DotenvDocument`] without interpolation or I/O.
    ///
    /// A leading UTF-8 BOM is ignored by the parser (it is not part of the
    /// first key), unquoted `#` only starts an inline comment when it is
    /// preceded by whitespace, and the original `source()` text is preserved.
    #[must_use]
    pub fn parse(content: &str) -> Self {
        let parsed = neotales_dotenv::parse(content);
        let mut nodes: Vec<DotenvNode> = parsed.nodes().map(DotenvNode::from).collect();
        fix_unquoted_hash_comments(&mut nodes, content);
        let mut index: HashMap<String, Vec<usize>> = HashMap::new();
        for (node_index, node) in nodes.iter().enumerate() {
            if let DotenvNode::Assignment { key, .. } = node {
                index.entry(key.clone()).or_default().push(node_index);
            }
        }
        Self {
            original_source: content.to_owned(),
            nodes,
            index,
            trailing_newline: content.ends_with('\n'),
        }
    }

    /// Returns the original source string the document was parsed from.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.original_source
    }

    /// Approximate resident size in bytes of this document's source, node text,
    /// and per-node/index overhead, used by host handle byte budgets.
    ///
    /// Counts retained `String` and `Vec` capacity, not just length, plus the
    /// index map's bucket capacity and each index vector's capacity. Blank
    /// nodes are included so flooding a document with empty lines is bounded
    /// by the same budget as assignment text.
    #[must_use]
    pub fn byte_size(&self) -> usize {
        let mut total = self.original_source.capacity();
        total = total.saturating_add(self.nodes.capacity().saturating_mul(Self::NODE_OVERHEAD));
        total = total.saturating_add(self.index.capacity().saturating_mul(Self::INDEX_OVERHEAD));
        for node in &self.nodes {
            total = total.saturating_add(match node {
                DotenvNode::Blank { .. } => 0,
                DotenvNode::Comment { text, .. } => text.capacity(),
                DotenvNode::Assignment {
                    key,
                    value,
                    inline_comment,
                    ..
                } => key
                    .capacity()
                    .saturating_add(value.capacity())
                    .saturating_add(inline_comment.as_ref().map_or(0, String::capacity)),
                DotenvNode::Invalid { text, message, .. } => {
                    text.capacity().saturating_add(message.capacity())
                }
            });
        }
        for (key, indices) in &self.index {
            total = total.saturating_add(key.capacity());
            total = total.saturating_add(
                indices
                    .capacity()
                    .saturating_mul(std::mem::size_of::<usize>()),
            );
        }
        total
    }

    /// Keys in `other` that [`Self::merge`] will insert. Existing keys are updated in place.
    fn new_keys_from(&self, other: &Self) -> usize {
        other
            .index
            .keys()
            .filter(|key| !self.index.contains_key(key.as_str()))
            .count()
    }

    /// Additional node-vector bytes if `nodes` grows to `final_node_len`.
    ///
    /// Projects `final_node_len.next_power_of_two()` (never below the current
    /// capacity) and amortized doubling (`old_cap * 2`, at least [`Self::MIN_NODE_CAP`]).
    /// When that exceeds the current capacity, the reservation includes both the
    /// new buffer and the old buffer that stays live until the copy finishes.
    /// A length that already fits allocates nothing; that capacity is in [`Self::byte_size`].
    fn node_realloc_bytes(&self, final_node_len: usize) -> usize {
        let old_node_cap = self.nodes.capacity();
        if final_node_len <= old_node_cap {
            return 0;
        }
        let pow2 = final_node_len
            .checked_next_power_of_two()
            .unwrap_or(usize::MAX);
        let doubled = old_node_cap
            .saturating_mul(2)
            .max(final_node_len)
            .max(Self::MIN_NODE_CAP);
        let proj_node_cap = pow2.max(doubled).max(old_node_cap);
        proj_node_cap
            .saturating_add(old_node_cap)
            .saturating_mul(std::mem::size_of::<DotenvNode>())
    }

    /// Additional index-map bytes if the map grows to `final_index_len` entries.
    ///
    /// Projects `final_index_len * 2` rounded up to a power of two (at least
    /// [`Self::MIN_INDEX_CAP`] and amortized doubling). When that exceeds the
    /// current capacity, the old table is added for the rehash overlap.
    fn index_realloc_bytes(&self, final_index_len: usize) -> usize {
        let old_index_cap = self.index.capacity();
        if final_index_len <= old_index_cap {
            return 0;
        }
        let proj_index_cap = final_index_len
            .saturating_mul(2)
            .checked_next_power_of_two()
            .unwrap_or(usize::MAX)
            .max(old_index_cap.saturating_mul(2))
            .max(Self::MIN_INDEX_CAP);
        proj_index_cap
            .saturating_add(old_index_cap)
            .saturating_mul(Self::INDEX_OVERHEAD)
    }

    fn container_growth_for(&self, new_keys: usize) -> usize {
        let final_node_len = self.nodes.len().saturating_add(new_keys);
        let final_index_len = self.index.len().saturating_add(new_keys);
        self.node_realloc_bytes(final_node_len)
            .saturating_add(self.index_realloc_bytes(final_index_len))
    }

    fn estimate_set_mutation(&self, key: &str, value: &str) -> usize {
        let occurrences = self.index.get(key).map(Vec::len).unwrap_or(0);
        if occurrences == 0 {
            key.len()
                .saturating_mul(2)
                .saturating_add(value.len())
                .saturating_add(Self::NODE_OVERHEAD)
                .saturating_add(Self::INDEX_OVERHEAD)
                .saturating_add(
                    std::mem::size_of::<usize>().saturating_mul(Self::MIN_USIZE_VEC_CAP),
                )
        } else {
            occurrences.saturating_mul(value.len().saturating_add(Self::NODE_OVERHEAD))
        }
    }

    /// Peak bytes a `set` may retain before the host reconciles to [`Self::byte_size`].
    ///
    /// `set` rewrites every duplicate assignment of `key`, so the reservation is
    /// `occurrences * projected_entry_bytes` plus container growth. A new key may
    /// reallocate the node vector and the index map; the reservation is the
    /// projected capacity (power-of-two length, and at least amortized doubling)
    /// plus the previous buffer that stays live until the copy or rehash finishes.
    /// The host adds a full clone of the current document on top of this estimate
    /// before it clones.
    #[must_use]
    pub fn estimate_set_bytes(&self, key: &str, value: &str) -> usize {
        let new_keys = usize::from(!self.index.contains_key(key));
        self.estimate_set_mutation(key, value)
            .saturating_add(self.container_growth_for(new_keys))
    }

    /// Bytes an append-style assignment may add, including duplicate updates.
    ///
    /// `add_variable` updates every existing assignment of `key`, same as `set`,
    /// and a new key takes the same node-vector and index-map reallocation peak.
    #[must_use]
    pub fn estimate_append_bytes(&self, key: &str, value: &str) -> usize {
        self.estimate_set_bytes(key, value)
    }

    /// Bytes merging `other` may add to `self`, excluding clones of either document.
    ///
    /// Walks `other`'s assignment nodes by reference. Duplicate source keys are
    /// counted once per assignment, which over-estimates and allocates nothing.
    /// Hosts reserve the source snapshot (same-handle or a detached document)
    /// and the destination rollback clone separately; this estimate is only the
    /// in-place growth, so those three peaks never share an unbudgeted overlap.
    ///
    /// Node growth reserves `final_node_len.next_power_of_two()` slots (never
    /// below the current capacity or amortized doubling) plus the old buffer
    /// when that projection exceeds it. Index growth reserves
    /// `(final_index_len * 2).next_power_of_two()` slots plus the old table for
    /// the rehash overlap. [`Self::merge`] reserves both containers up front so
    /// the live allocation is a single buffer, not a doubling chain.
    #[must_use]
    pub fn estimate_merge_bytes(&self, other: &Self) -> usize {
        let new_keys = self.new_keys_from(other);
        let mut total = self.container_growth_for(new_keys);
        for node in &other.nodes {
            if let DotenvNode::Assignment { key, value, .. } = node {
                total = total.saturating_add(self.estimate_set_mutation(key, value));
            }
        }
        total
    }

    /// Returns the number of nodes in the document.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns `true` when the document contains no nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Returns the node at `index`, or `None` if out of range.
    #[must_use]
    pub fn at(&self, index: usize) -> Option<DotenvNode> {
        self.nodes.get(index).cloned()
    }

    /// Returns all nodes in source order.
    #[must_use]
    pub fn nodes(&self) -> Vec<DotenvNode> {
        self.nodes.clone()
    }

    /// Returns the value assigned to `key`, or `None` if not present.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        let node_index = *self.index.get(key)?.last()?;
        match self.nodes.get(node_index) {
            Some(DotenvNode::Assignment { value, .. }) => Some(value.as_str()),
            _ => None,
        }
    }

    /// Returns `true` if `key` is present in the document.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Replaces the value of `key` in place, or appends a new assignment.
    ///
    /// # Errors
    ///
    /// Returns [`DotenvKeyError`] when `key` is not a valid variable name.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), DotenvKeyError> {
        validate_key(key)?;
        let indices = self.index.get(key).cloned();
        let Some(indices) = indices else {
            return self.upsert(key, value, auto_quote(value), false);
        };
        for node_index in indices {
            if let Some(DotenvNode::Assignment {
                value: existing,
                quote,
                ..
            }) = self.nodes.get_mut(node_index)
            {
                value.clone_into(existing);
                if *quote == DotenvQuoteStyle::Unquoted {
                    *quote = auto_quote(value);
                }
            }
        }
        Ok(())
    }

    fn rebuild_index(&mut self) {
        self.index.clear();
        for (node_index, node) in self.nodes.iter().enumerate() {
            if let DotenvNode::Assignment { key, .. } = node {
                self.index.entry(key.clone()).or_default().push(node_index);
            }
        }
    }

    /// Removes all assignments matching `key` while preserving all other nodes
    /// and source formatting. Returns `true` if `key` existed.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.nodes.len();
        self.nodes
            .retain(|node| !matches!(node, DotenvNode::Assignment { key: k, .. } if k == key));
        if self.nodes.len() != before {
            self.rebuild_index();
            true
        } else {
            false
        }
    }

    /// Returns every unique key in insertion order.
    #[must_use]
    pub fn keys(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for node in &self.nodes {
            if let DotenvNode::Assignment { key, .. } = node
                && seen.insert(key.as_str())
            {
                out.push(key.clone());
            }
        }
        out
    }

    /// Returns all full-line and inline comment texts in source order.
    #[must_use]
    pub fn comments(&self) -> Vec<String> {
        let mut out = Vec::new();
        for node in &self.nodes {
            match node {
                DotenvNode::Comment { text, .. } => out.push(text.clone()),
                DotenvNode::Assignment {
                    inline_comment: Some(comment),
                    ..
                } => out.push(comment.clone()),
                DotenvNode::Blank { .. }
                | DotenvNode::Assignment {
                    inline_comment: None,
                    ..
                }
                | DotenvNode::Invalid { .. } => {}
            }
        }
        out
    }

    /// Appends a blank line.
    pub fn add_blank(&mut self) {
        self.nodes.push(DotenvNode::Blank {
            span: DotenvSpan::default(),
        });
    }

    /// Appends a full-line `#` comment.
    pub fn add_comment(&mut self, text: &str) {
        self.nodes.push(DotenvNode::Comment {
            text: text.to_owned(),
            span: DotenvSpan::default(),
        });
    }

    /// Appends an inline comment to the preceding variable, or a full-line
    /// comment if the preceding node is not a variable.
    pub fn add_inline_comment(&mut self, text: &str) {
        if let Some(DotenvNode::Assignment { inline_comment, .. }) = self.nodes.last_mut() {
            match inline_comment {
                Some(existing) => {
                    existing.push(' ');
                    existing.push_str(text);
                }
                None => *inline_comment = Some(text.to_owned()),
            }
            return;
        }
        self.add_comment(text);
    }

    /// Appends or updates a `KEY=value` assignment.
    ///
    /// # Errors
    ///
    /// Returns [`DotenvKeyError`] when `key` is not a valid variable name.
    pub fn add_variable(&mut self, key: &str, value: &str) -> Result<(), DotenvKeyError> {
        self.add_variable_with(key, value, false)
    }

    /// Appends or updates an `export KEY=value` assignment.
    ///
    /// # Errors
    ///
    /// Returns [`DotenvKeyError`] when `key` is not a valid variable name.
    pub fn add_exported_variable(&mut self, key: &str, value: &str) -> Result<(), DotenvKeyError> {
        self.add_variable_with(key, value, true)
    }

    fn add_variable_with(
        &mut self,
        key: &str,
        value: &str,
        exported: bool,
    ) -> Result<(), DotenvKeyError> {
        validate_key(key)?;
        if let Some(first @ ('"' | '\'')) = value.chars().next()
            && value.len() >= 2
            && value.ends_with(first)
        {
            let inner = &value[first.len_utf8()..value.len() - 1];
            let quote = match first {
                '\'' => DotenvQuoteStyle::Single,
                _ => DotenvQuoteStyle::Double,
            };
            return self.upsert(key, inner, quote, exported);
        }
        self.upsert(key, value, auto_quote(value), exported)
    }

    fn upsert(
        &mut self,
        key: &str,
        value: &str,
        quote: DotenvQuoteStyle,
        exported: bool,
    ) -> Result<(), DotenvKeyError> {
        validate_key(key)?;
        if let Some(indices) = self.index.get(key).cloned() {
            for node_index in indices {
                if let Some(DotenvNode::Assignment {
                    value: existing,
                    quote: q,
                    exported: exp,
                    ..
                }) = self.nodes.get_mut(node_index)
                {
                    value.clone_into(existing);
                    *q = quote;
                    *exp = exported;
                }
            }
            return Ok(());
        }
        let node_index = self.nodes.len();
        self.nodes.push(DotenvNode::Assignment {
            exported,
            key: key.to_owned(),
            value: value.to_owned(),
            quote,
            inline_comment: None,
            span: DotenvSpan::default(),
        });
        self.index
            .entry(key.to_owned())
            .or_default()
            .push(node_index);
        Ok(())
    }

    /// Merges every key from `other` into `self` in `other`'s insertion order.
    ///
    /// Borrows each key and its last value from `other` and copies them into
    /// `self`. Duplicate keys are applied once, matching [`Self::to_pairs`],
    /// without allocating an intermediate `Vec<(String, String)>`.
    ///
    /// Reserves the node vector exactly and the index map once, before any
    /// insert, so growth is a single allocation. [`Self::estimate_merge_bytes`]
    /// still budgets the conservative power-of-two capacity plus the old buffer
    /// that overlaps that allocation.
    pub fn merge(&mut self, other: &Self) {
        let new_keys = self.new_keys_from(other);
        if new_keys > 0 && self.nodes.len().checked_add(new_keys).is_some() {
            self.nodes.reserve_exact(new_keys);
        }
        if new_keys > 0 && self.index.len().checked_add(new_keys).is_some() {
            // `HashMap` has no `reserve_exact` on this toolchain. `reserve` still
            // allocates the final table once; its capacity stays within the
            // `final_len * 2` power-of-two budget except the 1-key table, which
            // [`Self::MIN_INDEX_CAP`] covers.
            self.index.reserve(new_keys);
        }
        for (node_index, node) in other.nodes.iter().enumerate() {
            let DotenvNode::Assignment { key, .. } = node else {
                continue;
            };
            let Some(indices) = other.index.get(key.as_str()) else {
                continue;
            };
            // First-seen order, last value — the same sequence `to_pairs` emits.
            if indices.first().copied() != Some(node_index) {
                continue;
            }
            let Some(last_index) = indices.last().copied() else {
                continue;
            };
            let Some(DotenvNode::Assignment { value, .. }) = other.nodes.get(last_index) else {
                continue;
            };
            let _ = self.set(key, value);
        }
    }

    /// Returns the first parse error encountered in the document, if any.
    #[must_use]
    pub fn first_invalid(&self) -> Option<DotenvInvalid> {
        self.nodes.iter().find_map(|node| match node {
            DotenvNode::Invalid { message, span, .. } => Some(DotenvInvalid {
                message: message.clone(),
                span: *span,
            }),
            _ => None,
        })
    }

    /// Returns key-value pairs in insertion order.
    #[must_use]
    pub fn to_pairs(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut positions: HashMap<&str, usize> = HashMap::new();
        for node in &self.nodes {
            if let DotenvNode::Assignment { key, value, .. } = node {
                if let Some(&position) = positions.get(key.as_str()) {
                    value.clone_into(&mut out[position].1);
                } else {
                    positions.insert(key.as_str(), out.len());
                    out.push((key.clone(), value.clone()));
                }
            }
        }
        out
    }

    /// Renders the document with `export ` prefixed on every assignment line.
    ///
    /// Rendering normalizes line endings to LF (`\n`); `source()` still returns
    /// the original text including any CRLF.
    #[must_use]
    pub fn to_exports(&self) -> String {
        self.render(true)
    }

    fn render(&self, export_all: bool) -> String {
        let mut out = String::new();
        for (position, node) in self.nodes.iter().enumerate() {
            if position > 0 {
                out.push('\n');
            }
            match node {
                DotenvNode::Blank { .. } => {}
                DotenvNode::Comment { text, .. } => write_comment(&mut out, text),
                DotenvNode::Invalid { text, .. } => out.push_str(text),
                DotenvNode::Assignment {
                    exported,
                    key,
                    value,
                    quote,
                    inline_comment,
                    ..
                } => write_assignment(
                    &mut out,
                    *exported || export_all,
                    key,
                    value,
                    *quote,
                    inline_comment.as_deref(),
                ),
            }
        }
        if self.trailing_newline && !self.nodes.is_empty() {
            out.push('\n');
        }
        out
    }
}

impl fmt::Display for DotenvDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render(false))
    }
}

fn auto_quote(value: &str) -> DotenvQuoteStyle {
    if value != value.trim() || value.contains('`') {
        return DotenvQuoteStyle::Double;
    }
    if value.starts_with('`') || value.ends_with('`') {
        return DotenvQuoteStyle::Double;
    }
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if matches!(
            ch,
            '"' | '\'' | '\n' | '\r' | '\t' | '=' | '#' | '\u{8}' | '\u{c}' | '\u{b}'
        ) {
            return DotenvQuoteStyle::Double;
        }
        if ch == '\\'
            && let Some(&next) = chars.peek()
            && matches!(next, '\\' | 'n' | 'r' | 't' | 'u' | 'U' | 'b' | 'f')
        {
            return DotenvQuoteStyle::Double;
        }
    }
    DotenvQuoteStyle::Unquoted
}

fn write_comment(out: &mut String, text: &str) {
    let mut lines = text.split('\n');
    if let Some(first) = lines.next() {
        let line = first.strip_suffix('\r').unwrap_or(first);
        out.push('#');
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
        for rest in lines {
            let line = rest.strip_suffix('\r').unwrap_or(rest);
            out.push('\n');
            out.push('#');
            if !line.is_empty() {
                out.push(' ');
                out.push_str(line);
            }
        }
    }
}

fn write_assignment(
    out: &mut String,
    exported: bool,
    key: &str,
    value: &str,
    quote: DotenvQuoteStyle,
    inline_comment: Option<&str>,
) {
    debug_assert!(is_valid_key(key), "only validated keys are rendered");
    if exported {
        out.push_str("export ");
    }
    out.push_str(key);
    out.push('=');
    match quote {
        DotenvQuoteStyle::Unquoted => out.push_str(value),
        DotenvQuoteStyle::Single => {
            out.push('\'');
            for ch in value.chars() {
                match ch {
                    '\'' => out.push_str("\\'"),
                    '\\' => out.push_str("\\\\"),
                    _ => out.push(ch),
                }
            }
            out.push('\'');
        }
        DotenvQuoteStyle::Double | DotenvQuoteStyle::Raw => {
            let delim = if quote == DotenvQuoteStyle::Raw {
                '`'
            } else {
                '"'
            };
            out.push(delim);
            for ch in value.chars() {
                if ch == delim {
                    out.push('\\');
                    out.push(ch);
                    continue;
                }
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\u{8}' => out.push_str("\\b"),
                    _ => out.push(ch),
                }
            }
            out.push(delim);
        }
    }
    if let Some(comment) = inline_comment {
        let mut lines = comment.split('\n');
        let raw_first = lines.next().unwrap_or_default();
        let first = raw_first.strip_suffix('\r').unwrap_or(raw_first);
        out.push_str(" #");
        if !first.is_empty() {
            out.push(' ');
            out.push_str(first);
        }
        for rest in lines {
            let line = rest.strip_suffix('\r').unwrap_or(rest);
            out.push('\n');
            out.push('#');
            if !line.is_empty() {
                out.push(' ');
                out.push_str(line);
            }
        }
    }
}

/// Parses dotenv `content` into ordered `(key, value)` pairs.
#[must_use]
pub fn parse(content: &str) -> Vec<(String, String)> {
    DotenvDocument::parse(content).to_pairs()
}

/// Parses dotenv `content` into a [`DotenvDocument`].
#[must_use]
pub fn parse_document(content: &str) -> DotenvDocument {
    DotenvDocument::parse(content)
}

/// Serializes ordered `(key, value)` pairs into dotenv text.
///
/// Invalid keys are skipped instead of being injected verbatim; the JavaScript
/// boundary rejects them with `TypeError` before reaching this function.
#[must_use]
pub fn stringify_pairs(pairs: &[(String, String)]) -> String {
    let mut doc = DotenvDocument::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for (key, value) in pairs {
        if !is_valid_key(key) {
            continue;
        }
        let (inner, quote) = if let Some(first @ ('"' | '\'')) = value.chars().next()
            && value.len() >= 2
            && value.ends_with(first)
        {
            let inner = &value[first.len_utf8()..value.len() - 1];
            let quote = match first {
                '\'' => DotenvQuoteStyle::Single,
                _ => DotenvQuoteStyle::Double,
            };
            (inner, quote)
        } else {
            (value.as_str(), auto_quote(value))
        };
        if let Some(&position) = positions.get(key) {
            if let DotenvNode::Assignment {
                value: existing,
                quote: existing_quote,
                ..
            } = &mut doc.nodes[position]
            {
                inner.clone_into(existing);
                *existing_quote = quote;
            }
            continue;
        }
        let node_index = doc.nodes.len();
        positions.insert(key.clone(), node_index);
        doc.index.entry(key.clone()).or_default().push(node_index);
        doc.nodes.push(DotenvNode::Assignment {
            exported: false,
            key: key.clone(),
            value: inner.to_owned(),
            quote,
            inline_comment: None,
            span: DotenvSpan::default(),
        });
    }
    doc.to_string()
}

/// Recomputes unquoted assignment values so `#` starts an inline comment only
/// at the start of the value or after whitespace, matching dotenv/bash
/// convention. The pinned parser splits at the first `#` regardless of
/// position; this restores `p#ss` and `http://x/#f` as literal values.
fn fix_unquoted_hash_comments(nodes: &mut [DotenvNode], source: &str) {
    let lines: Vec<&str> = source.split('\n').collect();
    for node in nodes.iter_mut() {
        let DotenvNode::Assignment {
            key,
            value,
            quote,
            inline_comment,
            span,
            ..
        } = node
        else {
            continue;
        };
        if *quote != DotenvQuoteStyle::Unquoted {
            continue;
        }
        if span.line == 0 || span.line as usize > lines.len() {
            continue;
        }
        let line = lines[span.line as usize - 1]
            .strip_suffix('\r')
            .unwrap_or(lines[span.line as usize - 1]);
        let Some(eq) = line.find('=') else {
            continue;
        };
        let raw_value = &line[eq + 1..];
        let trimmed_start = raw_value.trim_start();
        let mut hash_index = None;
        let bytes = trimmed_start.as_bytes();
        for (index, byte) in bytes.iter().enumerate() {
            if *byte == b'#' && (index == 0 || bytes[index - 1].is_ascii_whitespace()) {
                hash_index = Some(index);
                break;
            }
        }
        match hash_index {
            Some(index) => {
                *value = trimmed_start[..index].trim_end().to_owned();
                *inline_comment = Some(trimmed_start[index + 1..].trim().to_owned());
            }
            None => {
                *value = trimmed_start.trim_end().to_owned();
                *inline_comment = None;
            }
        }
        let _ = key;
    }
}

/// Serializes a [`DotenvDocument`] into dotenv text.
#[must_use]
pub fn stringify_document(document: &DotenvDocument) -> String {
    document.to_string()
}

#[cfg(test)]
mod realloc_budget_tests {
    use super::DotenvDocument;

    #[test]
    fn merge_reserves_once_and_estimate_covers_overlap() {
        let mut src = DotenvDocument::new();
        for i in 0..40 {
            src.add_variable(&format!("K{i}"), "v").expect("valid key");
        }
        let mut dst = DotenvDocument::new();
        let estimate = dst.estimate_merge_bytes(&src);
        let final_node_len = 40usize;
        let proj_node_cap = final_node_len
            .checked_next_power_of_two()
            .unwrap()
            .max(DotenvDocument::MIN_NODE_CAP);
        let proj_index_cap = final_node_len
            .saturating_mul(2)
            .checked_next_power_of_two()
            .unwrap()
            .max(DotenvDocument::MIN_INDEX_CAP);
        let floor = proj_node_cap
            .saturating_mul(std::mem::size_of::<super::DotenvNode>())
            .saturating_add(proj_index_cap.saturating_mul(DotenvDocument::INDEX_OVERHEAD));
        assert!(
            estimate >= floor,
            "merge estimate {estimate} is below realloc floor {floor}"
        );

        dst.merge(&src);
        assert_eq!(dst.nodes.len(), 40);
        assert!(
            dst.nodes.capacity() <= proj_node_cap,
            "reserve_exact grew nodes to {} above {proj_node_cap}",
            dst.nodes.capacity()
        );
        assert!(
            dst.index.capacity() <= proj_index_cap,
            "index reserve grew to {} above {proj_index_cap}",
            dst.index.capacity()
        );

        while dst.index.len() < dst.index.capacity() && dst.nodes.len() < dst.nodes.capacity() {
            let n = dst.len();
            dst.add_variable(&format!("P{n}"), "v").expect("valid key");
        }
        let old_node_cap = dst.nodes.capacity();
        let old_index_cap = dst.index.capacity();
        let final_nodes = dst.nodes.len() + 1;
        let final_index = dst.index.len() + 1;
        let set_estimate = dst.estimate_set_bytes("NEW", "x");
        let mut set_floor = 0usize;
        if final_nodes > old_node_cap {
            let proj = final_nodes
                .next_power_of_two()
                .max(old_node_cap.saturating_mul(2))
                .max(DotenvDocument::MIN_NODE_CAP);
            set_floor += proj
                .saturating_add(old_node_cap)
                .saturating_mul(std::mem::size_of::<super::DotenvNode>());
        }
        if final_index > old_index_cap {
            let proj = final_index
                .saturating_mul(2)
                .next_power_of_two()
                .max(old_index_cap.saturating_mul(2))
                .max(DotenvDocument::MIN_INDEX_CAP);
            set_floor += proj
                .saturating_add(old_index_cap)
                .saturating_mul(DotenvDocument::INDEX_OVERHEAD);
        }
        assert!(set_floor > 0, "fixture did not force a container realloc");
        assert!(
            set_estimate >= set_floor,
            "set estimate {set_estimate} is below realloc floor {set_floor}"
        );
        assert_eq!(dst.estimate_append_bytes("NEW", "x"), set_estimate);
    }
}
