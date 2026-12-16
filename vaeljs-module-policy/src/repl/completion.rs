//! Lexical completion context for the interactive shell.
//!
//! The parser is deliberately small and never evaluates source. It classifies
//! the buffer up to the cursor as a command, module specifier, bare name, or
//! property path, and suppresses comments, ordinary strings, template text, and
//! ambiguous suffixes.

/// Byte replacement range in the source buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletionRange {
    /// Inclusive byte start.
    pub start: usize,
    /// Exclusive byte end.
    pub end: usize,
}

/// Lexical completion kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    /// A leading dot-command prefix (the eight shell commands).
    Command,
    /// A module specifier inside an import string.
    Module,
    /// A bare identifier (globals and session bindings).
    Name,
    /// A dotted property path rooted at a bare identifier.
    Property {
        /// Root identifier.
        root: String,
        /// Completed intermediate path segments.
        segments: Vec<String>,
    },
}

/// One getter-free completion request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionQuery {
    /// Byte range the accepted completion replaces.
    pub range: CompletionRange,
    /// Partial identifier or specifier prefix at the cursor.
    pub prefix: String,
    /// Lexical context kind.
    pub kind: CompletionKind,
}

const MAX_CONTEXT_BYTES: usize = 16 * 1024;
const MAX_PROPERTY_SEGMENTS: usize = 8;
const MAX_PREFIX_BYTES: usize = 256;
const MAX_SEGMENT_BYTES: usize = 256;
const MAX_CANDIDATE_BYTES: usize = 256;
const MAX_CANDIDATES: usize = 128;
const MAX_RESULT_BYTES: usize = 32 * 1024;

impl CompletionQuery {
    /// Returns whether this query stays within the public lexical bounds
    /// enforced before crossing into an engine adapter.
    #[must_use]
    pub fn is_within_limits(&self) -> bool {
        if self.prefix.len() > MAX_PREFIX_BYTES
            || self.range.start > self.range.end
            || self.range.end > MAX_CONTEXT_BYTES
        {
            return false;
        }
        match &self.kind {
            CompletionKind::Command | CompletionKind::Module | CompletionKind::Name => true,
            CompletionKind::Property { root, segments } => {
                if root.is_empty()
                    || root.len() > MAX_SEGMENT_BYTES
                    || segments.len() > MAX_PROPERTY_SEGMENTS
                {
                    return false;
                }
                let mut total = 0usize;
                for segment in segments {
                    if segment.is_empty() || segment.len() > MAX_SEGMENT_BYTES {
                        return false;
                    }
                    total = total.saturating_add(segment.len() + 1);
                }
                total <= MAX_CONTEXT_BYTES
            }
        }
    }
}

fn is_identifier_start(ch: char) -> bool {
    ch == '$' || ch == '_' || ch.is_ascii_alphabetic() || (ch as u32) >= 0x80
}

fn is_identifier_part(ch: char) -> bool {
    is_identifier_start(ch) || ch.is_ascii_digit()
}

fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    is_identifier_start(first) && chars.all(is_identifier_part)
}

/// Validates and bounds raw engine completion candidates before any editor or
/// display use. Enforces query bounds, prefix/syntax shape, per-candidate byte
/// limits, result count, and an aggregate byte budget.
#[must_use]
pub fn validate_completion_result(query: &CompletionQuery, candidates: Vec<String>) -> Vec<String> {
    if !query.is_within_limits() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let mut total = 0usize;
    for candidate in candidates {
        if out.len() >= MAX_CANDIDATES {
            break;
        }
        if candidate.is_empty()
            || candidate.len() > MAX_CANDIDATE_BYTES
            || candidate.chars().any(char::is_control)
        {
            continue;
        }
        if !candidate.starts_with(query.prefix.as_str()) {
            continue;
        }
        let valid_shape = match query.kind {
            CompletionKind::Command => candidate.bytes().all(|byte| byte.is_ascii_alphabetic()),
            CompletionKind::Module => true,
            CompletionKind::Name | CompletionKind::Property { .. } => {
                is_valid_identifier(&candidate)
            }
        };
        if !valid_shape {
            continue;
        }
        if out.iter().any(|existing| existing == &candidate) {
            continue;
        }
        let Some(next_total) = total.checked_add(candidate.len()) else {
            break;
        };
        if next_total > MAX_RESULT_BYTES {
            break;
        }
        total = next_total;
        out.push(candidate);
    }
    out
}

/// Parses the completion context at `cursor` (a UTF-8 byte index).
#[must_use]
pub fn parse_completion_context(source: &str, cursor: usize) -> Option<CompletionQuery> {
    if cursor > source.len() || cursor > MAX_CONTEXT_BYTES || !source.is_char_boundary(cursor) {
        return None;
    }
    let context = &source[..cursor];

    // Leading dot command on a primary line.
    let line_start = context.rfind('\n').map(|index| index + 1).unwrap_or(0);
    let line = &context[line_start..];
    let leading_ws = line.len() - line.trim_start_matches([' ', '\t']).len();
    let trimmed = &line[leading_ws..];
    if let Some(rest) = trimmed.strip_prefix('.')
        && rest.chars().all(|ch| ch.is_ascii_alphabetic())
    {
        let start = line_start + leading_ws + 1;
        return Some(CompletionQuery {
            range: CompletionRange { start, end: cursor },
            prefix: rest.to_string(),
            kind: CompletionKind::Command,
        });
    }

    let state = lexical_state(context);
    match state {
        LexState::LineComment | LexState::BlockComment | LexState::TemplateText => return None,
        LexState::String {
            quote_start,
            closed: false,
        } => {
            if !module_context_before_quote(&context[..quote_start]) {
                return None;
            }
            let prefix = &context[quote_start + 1..];
            if prefix.contains('\n') {
                return None;
            }
            return Some(CompletionQuery {
                range: CompletionRange {
                    start: quote_start + 1,
                    end: cursor,
                },
                prefix: prefix.to_string(),
                kind: CompletionKind::Module,
            });
        }
        LexState::String { closed: true, .. } | LexState::Ground => {}
    }

    // Bare identifier/prefix at the cursor.
    let prefix_start = scan_identifier_start(context);
    let prefix = &context[prefix_start..];
    if !prefix.chars().all(is_ident_continue) {
        return None;
    }
    let before = &context[..prefix_start];
    let immediately_dot = before.ends_with('.');
    let immediate_optional = before.ends_with("?.");
    if immediately_dot || immediate_optional {
        if immediate_optional {
            return None;
        }
        return parse_property_query(context, prefix_start, prefix);
    }
    if prefix.is_empty() {
        return None;
    }
    Some(CompletionQuery {
        range: CompletionRange {
            start: prefix_start,
            end: cursor,
        },
        prefix: prefix.to_string(),
        kind: CompletionKind::Name,
    })
}

fn parse_property_query(
    context: &str,
    prefix_start: usize,
    prefix: &str,
) -> Option<CompletionQuery> {
    let mut segments_rev = Vec::new();
    let mut index = prefix_start;
    loop {
        if index == 0 || context.as_bytes()[index - 1] != b'.' {
            return None;
        }
        // Reject optional chaining before the dot.
        if index >= 2 && context.as_bytes()[index - 2] == b'?' {
            return None;
        }
        let dot_pos = index - 1;
        let root_end = trim_horizontal_end(&context[..dot_pos]);
        if root_end == 0 {
            return None;
        }
        let ident_start = scan_identifier_start(&context[..root_end]);
        let ident = &context[ident_start..root_end];
        if ident.is_empty()
            || !is_ident_start(ident.chars().next()?)
            || !ident.chars().all(is_ident_continue)
        {
            return None;
        }
        if segments_rev.len() >= MAX_PROPERTY_SEGMENTS {
            return None;
        }
        segments_rev.push(ident.to_string());
        let before_ident = &context[..ident_start];
        let before_trimmed = trim_horizontal_end(before_ident);
        if before_trimmed > 0 && context.as_bytes()[before_trimmed - 1] == b'.' {
            index = ident_start;
            continue;
        }
        if before_trimmed > 0 && context.as_bytes()[before_trimmed - 1] == b'?' {
            return None;
        }
        segments_rev.reverse();
        let root = segments_rev.remove(0);
        if root.is_empty() || segments_rev.len() > MAX_PROPERTY_SEGMENTS {
            return None;
        }
        return Some(CompletionQuery {
            range: CompletionRange {
                start: prefix_start,
                end: prefix_start + prefix.len(),
            },
            prefix: prefix.to_string(),
            kind: CompletionKind::Property {
                root,
                segments: segments_rev,
            },
        });
    }
}

fn trim_horizontal_end(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while end > 0 && (bytes[end - 1] == b' ' || bytes[end - 1] == b'\t') {
        end -= 1;
    }
    end
}

fn scan_identifier_start(text: &str) -> usize {
    let mut start = text.len();
    for (offset, ch) in text.char_indices().rev() {
        if is_ident_continue(ch) {
            start = offset;
        } else {
            break;
        }
    }
    start
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphabetic() || (!ch.is_ascii() && ch.is_alphanumeric())
}

fn is_ident_continue(ch: char) -> bool {
    is_ident_start(ch) || ch.is_ascii_digit() || (!ch.is_ascii() && ch.is_numeric())
}

enum LexState {
    Ground,
    LineComment,
    BlockComment,
    TemplateText,
    String { quote_start: usize, closed: bool },
}

fn lexical_state(context: &str) -> LexState {
    let bytes = context.as_bytes();
    let mut i = 0usize;
    let mut template_expr_stack: Vec<usize> = Vec::new();
    let mut in_template_text = false;
    let mut line_comment = false;
    let mut block_comment = false;
    while i < bytes.len() {
        let b = bytes[i];
        if line_comment {
            if b == b'\n' {
                line_comment = false;
            }
            i += 1;
            continue;
        }
        if block_comment {
            if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_template_text {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'`' {
                in_template_text = false;
                i += 1;
                continue;
            }
            if b == b'$' && bytes.get(i + 1) == Some(&b'{') {
                in_template_text = false;
                template_expr_stack.push(0);
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            block_comment = true;
            i += 2;
            continue;
        }
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start = i;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    closed = true;
                    i += 1;
                    break;
                }
                i += 1;
            }
            if !closed {
                return LexState::String {
                    quote_start: start,
                    closed: false,
                };
            }
            continue;
        }
        if b == b'`' {
            in_template_text = true;
            i += 1;
            continue;
        }
        if !template_expr_stack.is_empty() {
            if b == b'{' {
                if let Some(depth) = template_expr_stack.last_mut() {
                    *depth += 1;
                }
            } else if b == b'}'
                && let Some(depth) = template_expr_stack.last_mut()
            {
                if *depth == 0 {
                    template_expr_stack.pop();
                    in_template_text = true;
                } else {
                    *depth -= 1;
                }
            }
        }
        i += 1;
    }
    if line_comment {
        LexState::LineComment
    } else if block_comment {
        LexState::BlockComment
    } else if in_template_text || !template_expr_stack.is_empty() && in_template_text {
        LexState::TemplateText
    } else {
        LexState::Ground
    }
}

fn module_context_before_quote(before: &str) -> bool {
    let tokens = tail_tokens(before, 16);
    if tokens.is_empty() {
        return false;
    }
    let last = tokens.last().map(String::as_str);
    // `import("..."` or `Vael.getBuiltInModule("..."`
    if last == Some("(") {
        if tokens.len() >= 2 && tokens[tokens.len() - 2] == "import" {
            return true;
        }
        if tokens.len() >= 4 {
            let tail = &tokens[tokens.len() - 4..];
            if tail[0] == "Vael"
                && tail[1] == "."
                && tail[2] == "getBuiltInModule"
                && tail[3] == "("
            {
                return true;
            }
        }
    }
    // `import "..."` (no parenthesis)
    if last == Some("import") {
        return true;
    }
    // `import ... from '...'`
    if last == Some("from") {
        // Require an `import` earlier in the same statement-ish prefix.
        return tokens[..tokens.len() - 1]
            .iter()
            .any(|token| token == "import");
    }
    false
}

fn tail_tokens(text: &str, limit: usize) -> Vec<String> {
    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'\'' || b == b'"' || b == b'`' {
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push("<str>".to_string());
            if tokens.len() > limit {
                tokens.remove(0);
            }
            continue;
        }
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        if is_ident_start(ch) {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let Some(next) = text[i..].chars().next() else {
                    break;
                };
                if !is_ident_continue(next) {
                    break;
                }
                i += next.len_utf8();
            }
            tokens.push(text[start..i].to_string());
        } else {
            tokens.push(ch.to_string());
            i += ch.len_utf8();
        }
        if tokens.len() > limit {
            tokens.remove(0);
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_and_result_bounds_are_enforced() {
        let valid = parse_completion_context("obj.", 4).unwrap();
        assert!(valid.is_within_limits());
        assert!(
            validate_completion_result(
                &valid,
                vec![
                    "visible".to_string(),
                    "bad-name".to_string(),
                    "visible".to_string()
                ]
            ) == vec!["visible".to_string()]
        );
        let oversized_prefix = CompletionQuery {
            range: CompletionRange { start: 0, end: 0 },
            prefix: "x".repeat(1024),
            kind: CompletionKind::Name,
        };
        assert!(!oversized_prefix.is_within_limits());
        let oversized_segments = CompletionQuery {
            range: CompletionRange { start: 0, end: 1 },
            prefix: "a".to_string(),
            kind: CompletionKind::Property {
                root: "obj".to_string(),
                segments: vec!["seg".to_string(); 9],
            },
        };
        assert!(!oversized_segments.is_within_limits());
        assert!(
            validate_completion_result(&oversized_segments, vec!["alpha".to_string()]).is_empty()
        );
    }

    #[test]
    fn parses_commands_names_modules_and_properties() {
        assert_eq!(
            parse_completion_context(".he", 3).unwrap().kind,
            CompletionKind::Command
        );
        let module = parse_completion_context("import(\"vael:f", 14).unwrap();
        assert_eq!(module.kind, CompletionKind::Module);
        assert_eq!(module.prefix, "vael:f");
        let name = parse_completion_context("co", 2).unwrap();
        assert_eq!(name.kind, CompletionKind::Name);
        let property = parse_completion_context("obj.a.b", 7).unwrap();
        assert_eq!(
            property.kind,
            CompletionKind::Property {
                root: "obj".to_string(),
                segments: vec!["a".to_string()]
            }
        );
        assert_eq!(property.prefix, "b");
        assert!(parse_completion_context("// comment", 10).is_none());
        assert!(parse_completion_context("f().obj.a", 9).is_none());
        assert!(parse_completion_context("obj?.a", 6).is_none());
    }
}
