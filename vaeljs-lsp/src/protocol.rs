//! LSP protocol types, JSON-RPC 2.0 envelopes, and UTF-16 position helpers.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Zero-based line and UTF-16 code unit offset in a text document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Position {
    /// Zero-based line number.
    pub line: u32,
    /// Zero-based UTF-16 code unit offset on the line.
    pub character: u32,
}

impl Position {
    /// Creates a new [`Position`].
    #[must_use]
    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

/// Half-open span in a text document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Range {
    /// Inclusive start position.
    pub start: Position,
    /// Exclusive end position.
    pub end: Position,
}

impl Range {
    /// Creates a new [`Range`].
    #[must_use]
    pub const fn new(start: Position, end: Position) -> Self {
        Self { start, end }
    }
}

/// A location inside a resource, such as a line inside a text file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    /// Document URI (typically `file://...`).
    pub uri: String,
    /// Target range inside the document.
    pub range: Range,
}

/// Diagnostic severity level per LSP specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DiagnosticSeverity {
    /// Reports an error.
    Error = 1,
    /// Reports a warning.
    Warning = 2,
    /// Reports an information message.
    Information = 3,
    /// Reports a hint.
    Hint = 4,
}

impl Serialize for DiagnosticSeverity {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(*self as u8)
    }
}

impl<'de> Deserialize<'de> for DiagnosticSeverity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = u8::deserialize(deserializer)?;
        match code {
            1 => Ok(Self::Error),
            2 => Ok(Self::Warning),
            3 => Ok(Self::Information),
            4 => Ok(Self::Hint),
            other => Err(serde::de::Error::custom(format!(
                "invalid diagnostic severity `{other}`"
            ))),
        }
    }
}

/// A diagnostic such as a syntax error or invalid import specifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// The range at which the message applies.
    pub range: Range,
    /// Diagnostic severity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<DiagnosticSeverity>,
    /// Optional machine-readable diagnostic code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Human-readable name of the diagnostic source (`"vaeljs"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The diagnostic's message.
    pub message: String,
}

/// Format of a [`MarkupContent`] payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkupKind {
    /// Plain text content.
    PlainText,
    /// Markdown-formatted content.
    Markdown,
}

/// Formatted text content returned by hover and completion responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkupContent {
    /// Content markup kind.
    pub kind: MarkupKind,
    /// Content string.
    pub value: String,
}

impl MarkupContent {
    /// Creates a Markdown [`MarkupContent`].
    #[must_use]
    pub fn markdown(value: impl Into<String>) -> Self {
        Self {
            kind: MarkupKind::Markdown,
            value: value.into(),
        }
    }
}

/// Result of a `textDocument/hover` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hover {
    /// Hover contents.
    pub contents: MarkupContent,
    /// Optional source range to highlight.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
}

/// Kind of a completion item per LSP specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CompletionItemKind {
    /// Function completion item.
    Function = 3,
    /// Class completion item.
    Class = 7,
    /// Interface completion item.
    Interface = 8,
    /// Module completion item.
    Module = 9,
    /// Constant completion item.
    Constant = 21,
    /// Type parameter / type alias completion item.
    TypeParameter = 25,
}

impl Serialize for CompletionItemKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(*self as u8)
    }
}

impl<'de> Deserialize<'de> for CompletionItemKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = u8::deserialize(deserializer)?;
        match code {
            3 => Ok(Self::Function),
            7 => Ok(Self::Class),
            8 => Ok(Self::Interface),
            9 => Ok(Self::Module),
            21 => Ok(Self::Constant),
            25 => Ok(Self::TypeParameter),
            other => Err(serde::de::Error::custom(format!(
                "invalid completion item kind `{other}`"
            ))),
        }
    }
}

/// One completion suggestion returned by `textDocument/completion`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionItem {
    /// Display label and default inserted text.
    pub label: String,
    /// Item kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<CompletionItemKind>,
    /// Short signature or type detail.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Full Markdown documentation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub documentation: Option<MarkupContent>,
    /// Optional replacement text if different from `label`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insert_text: Option<String>,
}

/// List of completion items returned by `textDocument/completion`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionList {
    /// Whether further typing should re-query the server.
    pub is_incomplete: bool,
    /// Completion items.
    pub items: Vec<CompletionItem>,
}

/// Parameters for `textDocument/publishDiagnostics` notifications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishDiagnosticsParams {
    /// Document URI.
    pub uri: String,
    /// Optional document version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
    /// Computed diagnostics.
    pub diagnostics: Vec<Diagnostic>,
}

/// Text document identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextDocumentIdentifier {
    /// Document URI.
    pub uri: String,
}

/// Versioned text document identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionedTextDocumentIdentifier {
    /// Document URI.
    pub uri: String,
    /// Document version number.
    pub version: i64,
}

/// Text document item sent in `textDocument/didOpen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocumentItem {
    /// Document URI.
    pub uri: String,
    /// Language identifier (for example `"typescript"` or `"javascript"`).
    pub language_id: String,
    /// Initial document version.
    pub version: i64,
    /// Full UTF-8 document text.
    pub text: String,
}

/// Parameters for `textDocument/didOpen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DidOpenTextDocumentParams {
    /// Opened document metadata and text.
    pub text_document: TextDocumentItem,
}

/// One incremental or full text change event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocumentContentChangeEvent {
    /// Range replaced when incremental; `None` for full-document replacement.
    pub range: Option<Range>,
    /// Replacement text.
    pub text: String,
}

/// Parameters for `textDocument/didChange`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DidChangeTextDocumentParams {
    /// Target document and new version.
    pub text_document: VersionedTextDocumentIdentifier,
    /// Ordered content changes.
    pub content_changes: Vec<TextDocumentContentChangeEvent>,
}

/// Parameters for `textDocument/didClose`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DidCloseTextDocumentParams {
    /// Closed document identifier.
    pub text_document: TextDocumentIdentifier,
}

/// Parameters for `textDocument/didSave`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DidSaveTextDocumentParams {
    /// Saved document identifier.
    pub text_document: TextDocumentIdentifier,
    /// Optional saved document text.
    pub text: Option<String>,
}

/// Parameters for position-based requests (`hover`, `completion`, `definition`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocumentPositionParams {
    /// Target document identifier.
    pub text_document: TextDocumentIdentifier,
    /// Cursor position.
    pub position: Position,
}

/// Workspace folder entry in `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFolder {
    /// Folder URI.
    pub uri: String,
    /// Display name.
    pub name: String,
}

/// Parameters for `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    /// Legacy root URI.
    pub root_uri: Option<String>,
    /// Workspace folders.
    pub workspace_folders: Option<Vec<WorkspaceFolder>>,
}

/// Line-offset index converting between UTF-8 byte offsets and LSP UTF-16 positions.
///
/// All conversions clamp safely on out-of-range lines, out-of-range columns,
/// and mid-surrogate UTF-16 offsets so malformed client requests never panic.
#[derive(Debug, Clone)]
pub struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    /// Builds a [`LineIndex`] for `text`.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0usize];
        for (idx, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self { line_starts }
    }

    /// Converts a UTF-8 byte offset into a clamped zero-based LSP [`Position`].
    #[must_use]
    pub fn offset_to_position(&self, text: &str, offset: usize) -> Position {
        let mut clamped = offset.min(text.len());
        while clamped > 0 && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        let line = self
            .line_starts
            .partition_point(|&start| start <= clamped)
            .saturating_sub(1);
        let line_start = self.line_starts[line];
        let utf16_col: usize = text[line_start..clamped].chars().map(char::len_utf16).sum();
        Position::new(line as u32, utf16_col as u32)
    }

    /// Converts an LSP [`Position`] into a clamped UTF-8 byte offset inside `text`.
    #[must_use]
    pub fn position_to_offset(&self, text: &str, pos: Position) -> usize {
        let line = pos.line as usize;
        let Some(&line_start) = self.line_starts.get(line) else {
            return text.len();
        };
        let raw_line_end = self
            .line_starts
            .get(line + 1)
            .copied()
            .unwrap_or(text.len());
        let mut content_end = raw_line_end;
        if content_end > line_start && text.as_bytes()[content_end - 1] == b'\n' {
            content_end -= 1;
        }
        if content_end > line_start && text.as_bytes()[content_end - 1] == b'\r' {
            content_end -= 1;
        }

        let target = pos.character as usize;
        let mut utf16 = 0usize;
        for (rel_idx, ch) in text[line_start..content_end].char_indices() {
            if utf16 >= target {
                return line_start + rel_idx;
            }
            let next_utf16 = utf16 + ch.len_utf16();
            if next_utf16 > target {
                // Target landed in the middle of a surrogate pair; clamp to char start.
                return line_start + rel_idx;
            }
            utf16 = next_utf16;
        }
        content_end
    }
}

/// Applies an LSP [`TextDocumentContentChangeEvent`] to `text` without panicking.
pub fn apply_content_change(text: &mut String, change: &TextDocumentContentChangeEvent) {
    let Some(range) = change.range else {
        text.clear();
        text.push_str(&change.text);
        return;
    };
    let index = LineIndex::new(text);
    let start = index.position_to_offset(text, range.start);
    let end = index.position_to_offset(text, range.end);
    let (lo, hi) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    text.replace_range(lo..hi, &change.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_roundtrip_handles_emoji_and_out_of_bounds_clamping() {
        let text = "const a = \"😀\";\nconst b = 1;";
        let idx = LineIndex::new(text);
        // "😀" is 4 UTF-8 bytes and 2 UTF-16 code units, starting at UTF-16 col 11.
        let emoji_start = text.find('😀').expect("emoji");
        let pos_start = idx.offset_to_position(text, emoji_start);
        assert_eq!(pos_start, Position::new(0, 11));
        let pos_after = idx.offset_to_position(text, emoji_start + '😀'.len_utf8());
        assert_eq!(pos_after, Position::new(0, 13));

        // Mid-surrogate (col 12) clamps cleanly to emoji start instead of panicking.
        assert_eq!(
            idx.position_to_offset(text, Position::new(0, 12)),
            emoji_start
        );
        // Out-of-bounds line and column clamp cleanly to EOF / EOL.
        assert_eq!(
            idx.position_to_offset(text, Position::new(999, 999)),
            text.len()
        );
        assert_eq!(
            idx.position_to_offset(text, Position::new(0, 999)),
            text.find('\n').expect("newline")
        );
    }
}
