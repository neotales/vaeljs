//! Pure, zero-I/O dotenv parsing, document editing, and serialization core for
//! `vael:dotenv`.
//!
//! Wraps [`neotales_dotenv`] with zero filesystem or process I/O and adds
//! source-order-preserving key removal while retaining original [`source`](DotenvDocument::source)
//! text, blank lines, comments, inline comments, quoting styles, and `export`
//! prefixes.

use std::collections::HashSet;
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
    /// Last source column covered by the node (1-based; 0 if added programmatically).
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
    trailing_newline: bool,
}

impl DotenvDocument {
    /// Creates an empty dotenv document.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses `content` into a [`DotenvDocument`] without interpolation or I/O.
    #[must_use]
    pub fn parse(content: &str) -> Self {
        let parsed = neotales_dotenv::parse(content);
        Self {
            original_source: content.to_owned(),
            nodes: parsed.nodes().map(DotenvNode::from).collect(),
            trailing_newline: content.ends_with('\n'),
        }
    }

    /// Returns the original source string the document was parsed from.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.original_source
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
        self.nodes.iter().rev().find_map(|node| match node {
            DotenvNode::Assignment { key: k, value, .. } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    /// Returns `true` if `key` is present in the document.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Replaces the value of `key` in place, or appends a new assignment.
    pub fn set(&mut self, key: &str, value: &str) {
        let mut found = false;
        for node in &mut self.nodes {
            if let DotenvNode::Assignment {
                key: k,
                value: existing,
                quote,
                ..
            } = node
                && k == key
            {
                value.clone_into(existing);
                if *quote == DotenvQuoteStyle::Unquoted {
                    *quote = auto_quote(value);
                }
                found = true;
            }
        }
        if !found {
            self.upsert(key, value, auto_quote(value), false);
        }
    }

    /// Removes all assignments matching `key` while preserving all other nodes
    /// and source formatting. Returns `true` if `key` existed.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.nodes.len();
        self.nodes
            .retain(|node| !matches!(node, DotenvNode::Assignment { key: k, .. } if k == key));
        self.nodes.len() != before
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
    pub fn add_variable(&mut self, key: &str, value: &str) {
        self.add_variable_with(key, value, false);
    }

    /// Appends or updates an `export KEY=value` assignment.
    pub fn add_exported_variable(&mut self, key: &str, value: &str) {
        self.add_variable_with(key, value, true);
    }

    fn add_variable_with(&mut self, key: &str, value: &str, exported: bool) {
        if let Some(first @ ('"' | '\'')) = value.chars().next()
            && value.len() >= 2
            && value.ends_with(first)
        {
            let inner = &value[first.len_utf8()..value.len() - 1];
            let quote = match first {
                '\'' => DotenvQuoteStyle::Single,
                _ => DotenvQuoteStyle::Double,
            };
            self.upsert(key, inner, quote, exported);
            return;
        }
        self.upsert(key, value, auto_quote(value), exported);
    }

    fn upsert(&mut self, key: &str, value: &str, quote: DotenvQuoteStyle, exported: bool) {
        if !self.has(key) {
            self.nodes.push(DotenvNode::Assignment {
                exported,
                key: key.to_owned(),
                value: value.to_owned(),
                quote,
                inline_comment: None,
                span: DotenvSpan::default(),
            });
            return;
        }
        for node in &mut self.nodes {
            if let DotenvNode::Assignment {
                key: k,
                value: existing,
                quote: q,
                exported: exp,
                ..
            } = node
                && k == key
            {
                value.clone_into(existing);
                *q = quote;
                *exp = exported;
            }
        }
    }

    /// Merges every key from `other` into `self` in `other`'s insertion order.
    pub fn merge(&mut self, other: &Self) {
        for (key, value) in other.to_pairs() {
            self.set(&key, &value);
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
        for node in &self.nodes {
            if let DotenvNode::Assignment { key, value, .. } = node {
                if let Some((_, existing)) = out.iter_mut().find(|(k, _)| k == key) {
                    value.clone_into(existing);
                } else {
                    out.push((key.clone(), value.clone()));
                }
            }
        }
        out
    }

    /// Renders the document with `export ` prefixed on every assignment line.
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
    if value != value.trim() {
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
#[must_use]
pub fn stringify_pairs(pairs: &[(String, String)]) -> String {
    let mut doc = DotenvDocument::new();
    for (key, value) in pairs {
        doc.add_variable(key, value);
    }
    doc.to_string()
}

/// Serializes a [`DotenvDocument`] into dotenv text.
#[must_use]
pub fn stringify_document(document: &DotenvDocument) -> String {
    document.to_string()
}
