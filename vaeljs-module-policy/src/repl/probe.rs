//! Syntax completeness probe for the interactive REPL.
//!
//! The parser is the authority. Lexer tokens and comments are used only as
//! hints when parsing fails (delimiter closers for append probes and lexical
//! EOF classification). Budget checks run before parsing.

use std::panic::{AssertUnwindSafe, catch_unwind};

use deno_ast::MediaType;
use deno_ast::ParseDiagnostic;
use deno_ast::ParseParams;
use deno_ast::ParsedSource;
use deno_ast::StartSourcePos;
use deno_ast::parse_module;
use deno_ast::swc::ast::Expr;
use deno_ast::swc::ast::ModuleItem;
use deno_ast::swc::ast::Program;
use deno_ast::swc::ast::Stmt;
use deno_ast::swc::parser::error::SyntaxError;
use deno_ast::swc::parser::token::Token;

use super::Continuation;
use super::Diagnostic;
use super::JoinMode;
use super::Origin;
use super::REPL_INCOMPLETE;
use super::REPL_MAX_JS_DEPTH;
use super::REPL_MAX_SOURCE_BYTES;
use super::REPL_MAX_SOURCE_LINES;
use super::REPL_MAX_TS_DEPTH;
use super::REPL_SESSION_LIMIT;
use super::REPL_SYNTAX;
use super::SyntaxMode;

/// Result of the syntactic probe before planning.
#[derive(Clone, Debug)]
pub(crate) enum Analysis {
    Empty,
    More(Continuation),
    Invalid(Diagnostic),
    Complete(Complete),
}

/// Complete source ready for the turn planner.
#[derive(Clone, Debug)]
pub(crate) struct Complete {
    /// Normalized original source (for diagnostics/history).
    pub normalized_source: String,
    /// ECMAScript source passed to the planner.
    pub stripped_source: String,
}

/// Probes one source buffer.
pub(crate) fn analyze(source: &str, origin: &Origin) -> Analysis {
    let normalized = match normalize_source(source) {
        Ok(normalized) => normalized,
        Err(diag) => return Analysis::Invalid(diag),
    };
    if let Err(diag) = budget_check(&normalized, origin) {
        return Analysis::Invalid(diag);
    }
    let media = match origin.syntax {
        SyntaxMode::TypeScript => MediaType::TypeScript,
        SyntaxMode::JavaScript => MediaType::JavaScript,
    };

    // Object-vs-block disambiguation must run before the plain module parse:
    // `{ a: 1 }` is a valid block with a labelled statement.
    let object_candidate = if first_nontrivia_is_brace(&normalized, media) {
        object_wrapped_candidate(&normalized).and_then(|wrapped| {
            parse_clean(&wrapped, media).and_then(|parsed| {
                if is_sole_object_literal(&parsed) {
                    Some(wrapped)
                } else {
                    None
                }
            })
        })
    } else {
        None
    };
    if let Some(wrapped) = object_candidate {
        return finish_complete(&normalized, &wrapped, media, origin);
    }

    let plain = match classify_module_source(&normalized, media, origin) {
        Classified::Empty => return Analysis::Empty,
        Classified::More(cont) => return Analysis::More(cont),
        Classified::Invalid(diag) => {
            // An unfinished object-shaped input can outweigh a block-only
            // error when adding only the opening parenthesis is viable.
            if first_nontrivia_is_brace(&normalized, media) {
                let prefix = format!("({normalized}");
                if matches!(
                    classify_module_source(&prefix, media, origin),
                    Classified::More(_)
                ) {
                    return Analysis::More(Continuation {
                        join: JoinMode::WithNewline,
                        open_line: None,
                        open_column: None,
                    });
                }
            }
            return Analysis::Invalid(diag);
        }
        Classified::Complete => normalized.clone(),
    };
    finish_complete(&normalized, &plain, media, origin)
}

fn finish_complete(
    normalized_source: &str,
    parse_source: &str,
    media: MediaType,
    origin: &Origin,
) -> Analysis {
    let stripped = match origin.syntax {
        SyntaxMode::TypeScript => {
            match crate::typescript::strip(&origin.file_url(), parse_source.to_owned()) {
                Ok(stripped) => strip_leading_boms(&stripped).to_owned(),
                Err(error) => {
                    return Analysis::Invalid(
                        Diagnostic::new(REPL_SYNTAX, "cannot strip TypeScript syntax")
                            .with_origin(origin.display_path.display().to_string())
                            .with_cause(error),
                    );
                }
            }
        }
        SyntaxMode::JavaScript => strip_leading_boms(parse_source).to_owned(),
    };
    // For object-wrapped input the wrapper is part of the source. For plain TS
    // stripping, deno_ast preserves byte positions, so the JS parse uses the
    // stripped text as its own source.
    let _ = media;
    match classify_module_source(&stripped, MediaType::JavaScript, origin) {
        Classified::Complete | Classified::Empty => Analysis::Complete(Complete {
            normalized_source: normalized_source.to_owned(),
            stripped_source: stripped,
        }),
        Classified::More(cont) => Analysis::More(cont),
        Classified::Invalid(diag) => {
            let mut diag = diag;
            if diag.message.is_empty() {
                diag.message = "invalid JavaScript after type erasure".to_string();
            }
            Analysis::Invalid(diag)
        }
    }
}

fn strip_leading_boms(mut source: &str) -> &str {
    while let Some(rest) = source.strip_prefix('\u{feff}') {
        source = rest;
    }
    source
}

fn normalize_source(source: &str) -> Result<String, Diagnostic> {
    if source.contains('\0') {
        return Err(Diagnostic::new(REPL_SYNTAX, "source contains a NUL byte"));
    }
    let without_bom = strip_leading_boms(source);
    let normalized = if without_bom.contains('\r') {
        without_bom.replace("\r\n", "\n")
    } else {
        without_bom.to_string()
    };
    Ok(normalized)
}

fn budget_check(source: &str, origin: &Origin) -> Result<(), Diagnostic> {
    let origin_str = origin.display_path.display().to_string();
    if source.len() > REPL_MAX_SOURCE_BYTES {
        return Err(
            Diagnostic::new(REPL_SESSION_LIMIT, "input exceeds 256 KiB").with_origin(origin_str)
        );
    }
    let lines = source.split('\n').count();
    if lines > REPL_MAX_SOURCE_LINES {
        return Err(
            Diagnostic::new(REPL_SESSION_LIMIT, "input exceeds 4096 lines").with_origin(origin_str),
        );
    }
    let is_ts = origin.syntax == SyntaxMode::TypeScript;
    let max_depth = if is_ts {
        REPL_MAX_TS_DEPTH
    } else {
        REPL_MAX_JS_DEPTH
    };
    if !crate::cjs_exports::structural_parse_within_limits(source, max_depth, is_ts, true) {
        return Err(Diagnostic::new(
            REPL_SESSION_LIMIT,
            "input exceeds the structural nesting limit",
        )
        .with_origin(origin_str));
    }
    Ok(())
}

enum Classified {
    Empty,
    More(Continuation),
    Invalid(Diagnostic),
    Complete,
}

fn parse_clean(source: &str, media: MediaType) -> Option<ParsedSource> {
    let url = deno_ast::ModuleSpecifier::parse("file:///repl/probe")
        .unwrap_or_else(|_| deno_ast::ModuleSpecifier::parse("file:///").expect("valid URL"));
    let params = ParseParams {
        specifier: url,
        text: source.to_owned().into(),
        media_type: media,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    };
    let parsed = catch_unwind(AssertUnwindSafe(|| parse_module(params))).ok()?;
    let parsed = parsed.ok()?;
    if !parsed.diagnostics().is_empty() {
        return None;
    }
    Some(parsed)
}

fn parse_result(source: &str, media: MediaType) -> Result<ParsedSource, Option<ParseDiagnostic>> {
    let url = deno_ast::ModuleSpecifier::parse("file:///repl/probe")
        .unwrap_or_else(|_| deno_ast::ModuleSpecifier::parse("file:///").expect("valid URL"));
    let params = ParseParams {
        specifier: url,
        text: source.to_owned().into(),
        media_type: media,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    };
    match catch_unwind(AssertUnwindSafe(|| parse_module(params))) {
        Ok(Ok(parsed)) => Ok(parsed),
        Ok(Err(diag)) => Err(Some(diag)),
        Err(_) => Err(None),
    }
}

fn classify_module_source(source: &str, media: MediaType, origin: &Origin) -> Classified {
    match parse_result(source, media) {
        Ok(parsed) => {
            let recovered: Vec<&ParseDiagnostic> = parsed
                .diagnostics()
                .iter()
                .chain(parsed.script_module_diagnostics().iter())
                .collect();
            if !recovered.is_empty() {
                let mut sorted = recovered;
                sorted.sort_by_key(|diag| {
                    let range = diag.range().as_byte_range(StartSourcePos::START_SOURCE_POS);
                    range.start
                });
                let diag = sorted[0];
                return classify_parse_diagnostic(diag, source, media, origin);
            }
            // A TS parser can accept a body-less declaration signature. Require
            // an explicit terminating semicolon before erasing it.
            if media == MediaType::TypeScript
                && has_unterminated_bodyless_function(&parsed)
                && !ends_with_semicolon(source)
            {
                return Classified::More(Continuation {
                    join: JoinMode::WithNewline,
                    open_line: None,
                    open_column: None,
                });
            }
            if module_is_empty(&parsed) {
                Classified::Empty
            } else {
                Classified::Complete
            }
        }
        Err(Some(diag)) => classify_parse_diagnostic(&diag, source, media, origin),
        Err(None) => Classified::Invalid(
            Diagnostic::new(REPL_SYNTAX, "parser could not analyze input")
                .with_origin(origin.display_path.display().to_string()),
        ),
    }
}

fn module_is_empty(parsed: &ParsedSource) -> bool {
    let program = parsed.program();
    match program.as_ref() {
        Program::Module(module) => module
            .body
            .iter()
            .all(|item| matches!(item, ModuleItem::Stmt(Stmt::Empty(_)))),
        Program::Script(script) => script.body.is_empty(),
    }
}

fn has_unterminated_bodyless_function(parsed: &ParsedSource) -> bool {
    let program = parsed.program();
    let Program::Module(module) = program.as_ref() else {
        return false;
    };
    module.body.iter().any(|item| match item {
        ModuleItem::Stmt(Stmt::Decl(deno_ast::swc::ast::Decl::Fn(func))) => {
            func.function.body.is_none() && !func.declare
        }
        _ => false,
    })
}

fn ends_with_semicolon(source: &str) -> bool {
    let trimmed = source.trim_end();
    trimmed.ends_with(';')
}

fn diagnostic_from_parse(
    diag: &ParseDiagnostic,
    source: &str,
    origin: &Origin,
    code: &'static str,
) -> Diagnostic {
    let range = diag.range().as_byte_range(StartSourcePos::START_SOURCE_POS);
    let position = diag.display_position();
    let message = diag.kind().msg().into_owned();
    let excerpt = source
        .get(range.start.min(source.len())..range.end.min(source.len()))
        .map(|text| text.chars().take(200).collect::<String>());
    let mut out = Diagnostic::new(code, message)
        .with_origin(origin.display_path.display().to_string())
        .with_position(position.line_number as u32, position.column_number as u32)
        .with_cause(diag.kind().msg().into_owned());
    if let Some(excerpt) = excerpt
        && !excerpt.is_empty()
    {
        out = out.with_excerpt(excerpt);
    }
    out
}

fn classify_parse_diagnostic(
    diag: &ParseDiagnostic,
    source: &str,
    media: MediaType,
    origin: &Origin,
) -> Classified {
    let kind = diag.kind();
    let range = diag.range().as_byte_range(StartSourcePos::START_SOURCE_POS);
    let source_len = source.len();
    let at_frontier = parse_error_at_frontier(diag, source, media, &range);

    match kind {
        SyntaxError::UnterminatedBlockComment => {
            if only_frontier_error(diag, source_len) {
                return Classified::More(Continuation {
                    join: JoinMode::WithNewline,
                    open_line: Some(diag.display_position().line_number as u32),
                    open_column: Some(diag.display_position().column_number as u32),
                });
            }
            Classified::Invalid(diagnostic_from_parse(diag, source, origin, REPL_SYNTAX))
        }
        SyntaxError::UnterminatedTpl => {
            if only_frontier_error(diag, source_len) {
                return Classified::More(Continuation {
                    join: JoinMode::WithNewline,
                    open_line: Some(diag.display_position().line_number as u32),
                    open_column: Some(diag.display_position().column_number as u32),
                });
            }
            Classified::Invalid(diagnostic_from_parse(diag, source, origin, REPL_SYNTAX))
        }
        SyntaxError::UnterminatedStrLit => {
            if contains_unescaped_newline_in_last_string(source) {
                return Classified::Invalid(diagnostic_from_parse(
                    diag,
                    source,
                    origin,
                    REPL_SYNTAX,
                ));
            }
            let trailing_backslashes = source.chars().rev().take_while(|&c| c == '\\').count();
            let join = if trailing_backslashes % 2 == 1 {
                JoinMode::WithNewline
            } else {
                JoinMode::WithoutNewline
            };
            Classified::More(Continuation {
                join,
                open_line: Some(diag.display_position().line_number as u32),
                open_column: Some(diag.display_position().column_number as u32),
            })
        }
        SyntaxError::InvalidStrEscape
            if source.trim_end().ends_with('\\')
                && source.chars().rev().take_while(|&c| c == '\\').count() % 2 == 1 =>
        {
            Classified::More(Continuation {
                join: JoinMode::WithNewline,
                open_line: Some(diag.display_position().line_number as u32),
                open_column: Some(diag.display_position().column_number as u32),
            })
        }
        SyntaxError::InvalidIdentInAsync
            if source.trim_end().ends_with("await") && range.end >= source_len =>
        {
            Classified::More(Continuation {
                join: JoinMode::WithNewline,
                open_line: Some(diag.display_position().line_number as u32),
                open_column: Some(diag.display_position().column_number as u32),
            })
        }
        SyntaxError::UnterminatedRegExp
        | SyntaxError::InvalidStrEscape
        | SyntaxError::InvalidUnicodeEscape
        | SyntaxError::BadCharacterEscapeSequence { .. }
        | SyntaxError::LineBreakInThrow
        | SyntaxError::LineBreakBeforeArrow
        | SyntaxError::InvalidAssignTarget
        | SyntaxError::NotSimpleAssign
        | SyntaxError::InvalidPat
        | SyntaxError::InvalidExpr
        | SyntaxError::ExpectedDigit { .. }
        | SyntaxError::IdentAfterNum
        | SyntaxError::UnexpectedChar { .. }
        | SyntaxError::InvalidIdentChar
        | SyntaxError::LegacyDecimal
        | SyntaxError::LegacyOctal
        | SyntaxError::LegacyCommentInModule
        | SyntaxError::EvalAndArgumentsInStrict
        | SyntaxError::IllegalLanguageModeDirective
        | SyntaxError::DuplicateLabel(_)
        | SyntaxError::MultipleDefault { .. }
        | SyntaxError::ReservedWordInImport
        | SyntaxError::AssignProperty
        | SyntaxError::TopLevelAwaitInScript
        | SyntaxError::AwaitInFunction
        | SyntaxError::ReturnNotAllowed
        | SyntaxError::NonTopLevelImportExport
        | SyntaxError::ImportExportInScript
        | SyntaxError::CommaAfterRestElement
        | SyntaxError::NonLastRestParam
        | SyntaxError::SpreadInParenExpr
        | SyntaxError::EmptyParenExpr
        | SyntaxError::PrivateConstructor
        | SyntaxError::ConstructorAccessor
        | SyntaxError::DuplicateConstructor
        | SyntaxError::AsyncConstructor
        | SyntaxError::GetterParam
        | SyntaxError::SetterParam
        | SyntaxError::SetterParamRequired
        | SyntaxError::RestPatInSetter
        | SyntaxError::Hash => {
            Classified::Invalid(diagnostic_from_parse(diag, source, origin, REPL_SYNTAX))
        }
        _ => {
            if !at_frontier && !is_incomplete_kind(kind) {
                return Classified::Invalid(diagnostic_from_parse(
                    diag,
                    source,
                    origin,
                    REPL_SYNTAX,
                ));
            }
            if !is_incomplete_kind(kind) {
                return Classified::Invalid(diagnostic_from_parse(
                    diag,
                    source,
                    origin,
                    REPL_SYNTAX,
                ));
            }
            if !at_frontier && !append_probe_succeeds(source, media, diag, kind) {
                return Classified::Invalid(diagnostic_from_parse(
                    diag,
                    source,
                    origin,
                    REPL_SYNTAX,
                ));
            }
            if at_frontier || append_probe_succeeds(source, media, diag, kind) {
                Classified::More(Continuation {
                    join: JoinMode::WithNewline,
                    open_line: Some(diag.display_position().line_number as u32),
                    open_column: Some(diag.display_position().column_number as u32),
                })
            } else {
                Classified::Invalid(diagnostic_from_parse(diag, source, origin, REPL_SYNTAX))
            }
        }
    }
}

fn only_frontier_error(diag: &ParseDiagnostic, source_len: usize) -> bool {
    let range = diag.range().as_byte_range(StartSourcePos::START_SOURCE_POS);
    range.end >= source_len || range.start >= source_len || range.start == source_len
}

fn parse_error_at_frontier(
    diag: &ParseDiagnostic,
    source: &str,
    media: MediaType,
    range: &std::ops::Range<usize>,
) -> bool {
    if kind_is_eof(diag.kind()) {
        return true;
    }
    let last_end = last_significant_token_end(source, media).unwrap_or(source.len());
    range.start >= last_end || (range.start == range.end && range.start >= last_end)
}

fn last_significant_token_end(source: &str, media: MediaType) -> Option<usize> {
    let items = catch_unwind(AssertUnwindSafe(|| deno_ast::lex(source, media))).ok()?;
    items
        .into_iter()
        .filter_map(|item| match item.inner {
            deno_ast::TokenOrComment::Token(_) => Some(item.range.end),
            deno_ast::TokenOrComment::Comment { .. } => None,
        })
        .max()
}

fn kind_is_eof(kind: &SyntaxError) -> bool {
    matches!(kind, SyntaxError::Eof)
        || matches!(kind, SyntaxError::Expected(_, got) if got == "eof")
}

fn is_incomplete_kind(kind: &SyntaxError) -> bool {
    matches!(
        kind,
        SyntaxError::Eof
            | SyntaxError::Expected(_, _)
            | SyntaxError::Unexpected { .. }
            | SyntaxError::ExpectedIdent
            | SyntaxError::ExpectedSemi
            | SyntaxError::ExpectedSemiForExprStmt { .. }
            | SyntaxError::TS1003
            | SyntaxError::TS1005
            | SyntaxError::TS1109
            | SyntaxError::TS1110
            | SyntaxError::ConstDeclarationsRequireInitialization
            | SyntaxError::PatVarWithoutInit
            | SyntaxError::UsingDeclNotAllowedForForInLoop
            | SyntaxError::InitRequiredForUsingDecl
    )
}

/// Returns whether the unterminated string appears to cross a physical newline
/// rather than ending at EOF while still on its opening line.
fn contains_unescaped_newline_in_last_string(source: &str) -> bool {
    let bytes = source.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut in_line_comment = false;
    let mut block_comment_depth = 0usize;
    let mut last_quote_line_has_newline = false;
    let mut saw_newline_after_quote = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_line_comment {
            if b == b'\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if block_comment_depth > 0 {
            if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
                block_comment_depth += 1;
                i += 2;
                continue;
            }
            if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                block_comment_depth -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if b == b'\n' {
                saw_newline_after_quote = true;
            }
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
                saw_newline_after_quote = false;
            }
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            block_comment_depth += 1;
            i += 2;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            saw_newline_after_quote = false;
            last_quote_line_has_newline = false;
            i += 1;
            continue;
        }
        if b == b'\n' {
            last_quote_line_has_newline = true;
        }
        i += 1;
    }
    quote.is_some() && saw_newline_after_quote && !last_quote_line_has_newline
}

fn first_nontrivia_is_brace(source: &str, media: MediaType) -> bool {
    let items = catch_unwind(AssertUnwindSafe(|| deno_ast::lex(source, media))).unwrap_or_default();
    items
        .iter()
        .find_map(|item| match &item.inner {
            deno_ast::TokenOrComment::Comment { .. } => None,
            deno_ast::TokenOrComment::Token(token) => Some(token.clone()),
        })
        .is_some_and(|token| matches!(token, Token::LBrace))
}

fn object_wrapped_candidate(source: &str) -> Option<String> {
    let trimmed = source.trim_end();
    let candidate = trimmed.strip_suffix(';').unwrap_or(trimmed).trim_end();
    if candidate.is_empty() {
        return None;
    }
    Some(format!("({candidate}\n)"))
}

fn is_sole_object_literal(parsed: &ParsedSource) -> bool {
    let program = parsed.program();
    let Program::Module(module) = program.as_ref() else {
        return false;
    };
    let mut items = module
        .body
        .iter()
        .filter(|item| !matches!(item, ModuleItem::Stmt(Stmt::Empty(_))));
    let Some(ModuleItem::Stmt(Stmt::Expr(expr_stmt))) = items.next() else {
        return false;
    };
    if items.next().is_some() {
        return false;
    }
    is_object_literal_expr(&expr_stmt.expr)
}

fn is_object_literal_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Object(_) => true,
        Expr::Paren(paren) => is_object_literal_expr(&paren.expr),
        Expr::TsAs(as_expr) => is_object_literal_expr(&as_expr.expr),
        Expr::TsSatisfies(satisfies) => is_object_literal_expr(&satisfies.expr),
        Expr::TsConstAssertion(assertion) => is_object_literal_expr(&assertion.expr),
        Expr::TsNonNull(non_null) => is_object_literal_expr(&non_null.expr),
        _ => false,
    }
}

fn append_probe_succeeds(
    source: &str,
    media: MediaType,
    _diag: &ParseDiagnostic,
    kind: &SyntaxError,
) -> bool {
    let closers = delimiter_closers(source, media);
    let fillers: &[&str] = &[
        "",
        "0",
        "__v",
        "= 0",
        ": 0",
        "0 : 0",
        "{}",
        "() {}",
        "\"m\"",
        "from \"m\"",
        "*/",
        "`",
    ];
    let mut candidates = Vec::new();
    for filler in fillers {
        if candidates.len() >= 16 {
            break;
        }
        candidates.push(format!("{source}\n{filler}{closers}"));
        // A close that needs a body, `from`, or an initializer can succeed
        // after the closers as well.
        if !closers.is_empty() && candidates.len() < 16 {
            candidates.push(format!("{source}\n{closers}{filler}"));
        }
        if *kind == SyntaxError::UnterminatedBlockComment && candidates.len() < 16 {
            candidates.push(format!("{source}*/"));
        }
    }
    candidates
        .iter()
        .any(|candidate| parse_clean(candidate, media).is_some())
}

fn delimiter_closers(source: &str, media: MediaType) -> String {
    let items = catch_unwind(AssertUnwindSafe(|| deno_ast::lex(source, media))).unwrap_or_default();
    let mut stack: Vec<char> = Vec::new();
    for item in items {
        let deno_ast::TokenOrComment::Token(token) = item.inner else {
            continue;
        };
        match token {
            Token::LParen => stack.push(')'),
            Token::LBracket => stack.push(']'),
            Token::LBrace | Token::DollarLBrace => stack.push('}'),
            Token::RParen | Token::RBracket | Token::RBrace => {
                if let Some(expected) = stack.last().copied()
                    && expected
                        == match token {
                            Token::RParen => ')',
                            Token::RBracket => ']',
                            Token::RBrace => '}',
                            _ => expected,
                        }
                {
                    stack.pop();
                }
            }
            _ => {}
        }
    }
    stack.iter().rev().copied().collect()
}

/// Converts a forced incomplete continuation into the diagnostic used by
/// `.load`, editor Ctrl+D, and pipe EOF.
pub fn incomplete_diagnostic(origin: &Origin, continuation: &Continuation) -> Diagnostic {
    let mut diag = Diagnostic::new(
        REPL_INCOMPLETE,
        "incomplete input; expected more before evaluation",
    )
    .with_origin(origin.display_path.display().to_string());
    if let (Some(line), Some(column)) = (continuation.open_line, continuation.open_column) {
        diag = diag.with_position(line, column);
    }
    diag
}
