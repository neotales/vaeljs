//! TypeScript entry and module files, reduced to ECMAScript by erasing type
//! syntax.
//!
//! Both `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS) share this stripper
//! behind the opt-in `typescript` feature so they accept and reject the exact
//! same TypeScript syntax with identical diagnostics.
//!
//! vaeljs runs the *erasable* subset of TypeScript: annotations, interfaces, type
//! aliases, generics, `as`/`satisfies`, `import type`, and the other constructs
//! that can be deleted without changing what the program does. Constructs that
//! need a transform (such as `enum`, `namespace`, parameter properties,
//! `import = require(...)`, `export = ...`, or angle-bracket assertions) are
//! rejected with the stripper's reason instead of being approximated.
//!
//! Type stripping does not type check. A type error is not reported, and the
//! program runs with whatever values it has at runtime. Erased text is replaced
//! by spaces, so line and column positions are preserved and engine stack
//! traces point into the original `.ts` source.
//!
//! `.tsx` and `.jsx` are not handled here: JSX needs parsing and code
//! generation, not erasure, and is not implemented. `.cts` is CommonJS
//! TypeScript and is not implemented either.

use deno_ast::MediaType;
use deno_ast::ParseParams;
use deno_ast::TypeStripOptions;
use deno_ast::parse_module;
use deno_ast::type_strip;
use url::Url;

/// Erases TypeScript syntax, returning ECMAScript that keeps source positions.
///
/// `specifier` is the module's URL (typically a `file:` URL); the stripper uses
/// it to name the file in its diagnostics. The source must already be UTF-8
/// text, so a file that is not valid UTF-8 fails before this function is
/// reached.
///
/// The result is parsed as an ECMAScript module, which is what both vaeljs
/// runtimes execute. Any error is a rejection, not a type error, because no
/// type checking happens: an unsupported construct names itself and its
/// position, while invalid TypeScript is reported with the parser's position
/// and source excerpt. The stripper consumes the source, so it is copied to
/// locate a syntax error after the fact.
/// Maximum `(`, `[`, `{`, `${` delimiter nesting depth accepted by the Wasm target
/// before invoking SWC's recursive-descent parser (prevents overflowing the
/// 1 MiB Wasm shadow stack).
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub const MAX_WASM_TS_NESTING_DEPTH: usize = 128;

/// Maximum nested `<...>` generic/comparison depth permitted on `wasm32` without
/// hitting a statement boundary.
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
const MAX_WASM_TS_ANGLE_DEPTH: usize = 64;

/// Maximum consecutive unary/prefix operator tokens permitted on `wasm32`.
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
const MAX_WASM_TS_UNARY_STREAK: usize = 64;

/// Maximum chained right-associative / logical expression operators permitted
/// within a single expression on `wasm32`.
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
const MAX_WASM_TS_CHAIN_DEPTH: usize = 128;

/// Maximum nested block-less control-flow prefixes (`if`, `else`, `while`, `for`,
/// `do`, `with`, `try`) permitted on `wasm32` before hitting `;`, `{`, or `}`.
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
const MAX_WASM_TS_CONTROL_FLOW_DEPTH: usize = 64;

/// Iterative single-pass TypeScript complexity guard powered by SWC's real
/// stateful [`Lexer`] (`wasm32` target pre-check before recursive-descent parsing).
///
/// Using SWC's lexer ensures regular expressions, template literals (`${...}`),
/// strings, escapes, comments, and Unicode identifiers are tokenized identically
/// to the parser, eliminating regex-literal desync bypasses while bounding:
/// - `(`, `[`, `{`, `${` delimiter nesting ([`MAX_WASM_TS_NESTING_DEPTH`])
/// - nested `<...>` generic/angle-bracket depth (`64`)
/// - consecutive unary/prefix operators (`64`)
/// - chained expression operators (`=>`, `?`, `**`, `=`, `||`, `&&`, `??`) (`128`)
/// - nested block-less control-flow prefixes (`64`)
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
fn check_wasm_ts_complexity(source: &str, max_delim_depth: usize) -> Result<(), String> {
    use deno_ast::swc::common::input::StringInput;
    use deno_ast::swc::lexer::Lexer;
    use deno_ast::swc::lexer::token::{BinOpToken, IdentLike, Keyword, KnownIdent, Token, Word};
    use deno_ast::{ES_VERSION, MediaType, StartSourcePos, get_syntax};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum DelimKind {
        Paren,
        Bracket,
        Brace,
    }

    #[derive(Clone, Copy)]
    struct DelimFrame {
        kind: DelimKind,
        saved_control_depth: usize,
        saved_chain_depth: usize,
    }

    fn token_can_end_statement(token: &Token) -> bool {
        matches!(
            token,
            Token::Word(_)
                | Token::RParen
                | Token::RBracket
                | Token::RBrace
                | Token::PlusPlus
                | Token::MinusMinus
                | Token::Num { .. }
                | Token::BigInt { .. }
                | Token::Str { .. }
                | Token::Regex(_, _)
                | Token::BackQuote
        )
    }

    fn token_is_asi_continuation(token: &Token) -> bool {
        matches!(
            token,
            Token::AssignOp(_)
                | Token::Arrow
                | Token::QuestionMark
                | Token::Dot
                | Token::Comma
                | Token::Colon
                | Token::Semi
                | Token::RParen
                | Token::RBracket
                | Token::LParen
                | Token::LBracket
                | Token::Template { .. }
        ) || matches!(
            token,
            Token::BinOp(op) if !matches!(op, BinOpToken::Add | BinOpToken::Sub)
        )
    }

    fn is_unary_prefix(token: &Token, after_member_dot: bool) -> bool {
        if after_member_dot {
            return false;
        }
        matches!(
            token,
            Token::Bang
                | Token::Tilde
                | Token::PlusPlus
                | Token::MinusMinus
                | Token::BinOp(BinOpToken::Add | BinOpToken::Sub)
                | Token::Word(Word::Keyword(
                    Keyword::TypeOf
                        | Keyword::Void
                        | Keyword::Delete
                        | Keyword::Await
                        | Keyword::Yield
                        | Keyword::New
                ))
                | Token::Word(Word::Ident(IdentLike::Known(
                    KnownIdent::Keyof | KnownIdent::Readonly | KnownIdent::Infer
                )))
        )
    }

    fn is_chained_expr_op(token: &Token) -> bool {
        matches!(
            token,
            Token::Arrow
                | Token::QuestionMark
                | Token::AssignOp(_)
                | Token::BinOp(
                    BinOpToken::Exp
                        | BinOpToken::LogicalOr
                        | BinOpToken::LogicalAnd
                        | BinOpToken::NullishCoalescing
                )
        )
    }

    fn is_statement_reset_keyword(token: &Token, had_line_break: bool) -> bool {
        match token {
            Token::Word(Word::Keyword(
                Keyword::Const
                | Keyword::Let
                | Keyword::Var
                | Keyword::Return
                | Keyword::Throw
                | Keyword::Break
                | Keyword::Continue
                | Keyword::Debugger
                | Keyword::If
                | Keyword::Else
                | Keyword::For
                | Keyword::While
                | Keyword::Do
                | Keyword::Switch
                | Keyword::Case
                | Keyword::Default_
                | Keyword::Try
                | Keyword::Catch
                | Keyword::Finally
                | Keyword::With
                | Keyword::Import
                | Keyword::Export,
            )) => true,
            Token::Word(Word::Ident(IdentLike::Known(
                KnownIdent::Type
                | KnownIdent::Interface
                | KnownIdent::Declare
                | KnownIdent::Enum
                | KnownIdent::Namespace
                | KnownIdent::Abstract,
            ))) if had_line_break => true,
            _ => false,
        }
    }

    fn is_control_flow_prefix(token: &Token, after_member_dot: bool) -> bool {
        if after_member_dot {
            return false;
        }
        matches!(
            token,
            Token::Word(Word::Keyword(
                Keyword::If
                    | Keyword::Else
                    | Keyword::While
                    | Keyword::For
                    | Keyword::Do
                    | Keyword::With
                    | Keyword::Try
            ))
        )
    }

    let start_pos = StartSourcePos::START_SOURCE_POS;
    let input = StringInput::new(
        source,
        start_pos.as_byte_pos(),
        (start_pos + source.len()).as_byte_pos(),
    );
    let lexer = Lexer::new(get_syntax(MediaType::TypeScript), ES_VERSION, input, None);

    let mut delim_stack: Vec<DelimFrame> = Vec::new();
    let mut angle_depth = 0usize;
    let mut unary_streak = 0usize;
    let mut chain_depth = 0usize;
    let mut control_depth = 0usize;
    let mut prev_token: Option<Token> = None;

    for token_and_span in lexer {
        let token = token_and_span.token;
        let had_line_break = token_and_span.had_line_break;
        let after_member_dot = matches!(prev_token.as_ref(), Some(Token::Dot));

        // Reset per-expression chains across ASI statement boundaries while still
        // catching multiline operator chains like `a =\n b =\n ...`.
        if had_line_break
            && prev_token.as_ref().is_some_and(token_can_end_statement)
            && !token_is_asi_continuation(&token)
        {
            chain_depth = 0;
            angle_depth = 0;
        }

        // Ignore lex errors and keep scanning remaining tokens so malformed prefixes
        // cannot suppress subsequent depth checks (real parse diagnostics are still
        // reported by `type_strip`).
        if !matches!(token, Token::Error(_)) {
            if is_unary_prefix(&token, after_member_dot) {
                unary_streak += 1;
                if unary_streak > MAX_WASM_TS_UNARY_STREAK {
                    return Err(format!(
                        "TypeScript consecutive unary operator count exceeds maximum {MAX_WASM_TS_UNARY_STREAK}"
                    ));
                }
            } else {
                unary_streak = 0;
            }

            if is_statement_reset_keyword(&token, had_line_break) {
                chain_depth = 0;
            } else if is_chained_expr_op(&token) {
                chain_depth += 1;
                if chain_depth > MAX_WASM_TS_CHAIN_DEPTH {
                    return Err(format!(
                        "TypeScript chained operator depth exceeds maximum {MAX_WASM_TS_CHAIN_DEPTH}"
                    ));
                }
            }

            if is_control_flow_prefix(&token, after_member_dot) {
                control_depth += 1;
                if control_depth > MAX_WASM_TS_CONTROL_FLOW_DEPTH {
                    return Err(format!(
                        "TypeScript control-flow nesting depth exceeds maximum {MAX_WASM_TS_CONTROL_FLOW_DEPTH}"
                    ));
                }
            }

            match &token {
                Token::LParen | Token::LBracket | Token::LBrace | Token::DollarLBrace => {
                    let kind = match &token {
                        Token::LParen => DelimKind::Paren,
                        Token::LBracket => DelimKind::Bracket,
                        _ => DelimKind::Brace,
                    };
                    if delim_stack.len() >= max_delim_depth {
                        return Err(format!(
                            "TypeScript delimiter nesting depth exceeds maximum {max_delim_depth}"
                        ));
                    }
                    delim_stack.push(DelimFrame {
                        kind,
                        saved_control_depth: control_depth,
                        saved_chain_depth: chain_depth,
                    });
                    if kind == DelimKind::Brace {
                        control_depth = 0;
                        chain_depth = 0;
                        angle_depth = 0;
                    }
                }
                Token::RParen => {
                    if delim_stack
                        .last()
                        .is_some_and(|f| f.kind == DelimKind::Paren)
                    {
                        let _ = delim_stack.pop();
                    }
                }
                Token::RBracket => {
                    if delim_stack
                        .last()
                        .is_some_and(|f| f.kind == DelimKind::Bracket)
                    {
                        let _ = delim_stack.pop();
                    }
                }
                Token::RBrace => {
                    if delim_stack
                        .last()
                        .is_some_and(|f| f.kind == DelimKind::Brace)
                    {
                        let frame = delim_stack.pop().expect("checked last brace frame");
                        chain_depth = frame.saved_chain_depth;
                        // Preserve enclosing control depth when `{}` was nested inside `()`/`[]`
                        // (e.g. `if (() => {})`), while clearing block statements (`if (c) {}`).
                        control_depth = if delim_stack
                            .last()
                            .is_some_and(|outer| outer.kind != DelimKind::Brace)
                        {
                            frame.saved_control_depth
                        } else {
                            0
                        };
                    } else {
                        control_depth = 0;
                    }
                    angle_depth = 0;
                }
                Token::Semi => {
                    // Only reset control-flow nesting at block/top-level `;` (not inside
                    // `for (init; cond; update)` parentheses).
                    if delim_stack
                        .last()
                        .is_none_or(|frame| frame.kind == DelimKind::Brace)
                    {
                        control_depth = 0;
                    }
                    chain_depth = 0;
                    angle_depth = 0;
                }
                Token::Comma => {
                    chain_depth = 0;
                }
                Token::Arrow => {
                    angle_depth = 0;
                }
                Token::BinOp(BinOpToken::Lt) => {
                    angle_depth += 1;
                    if angle_depth > MAX_WASM_TS_ANGLE_DEPTH {
                        return Err(format!(
                            "TypeScript angle-bracket nesting depth exceeds maximum {MAX_WASM_TS_ANGLE_DEPTH}"
                        ));
                    }
                }
                Token::BinOp(BinOpToken::Gt | BinOpToken::GtEq) => {
                    angle_depth = angle_depth.saturating_sub(1);
                }
                Token::BinOp(BinOpToken::RShift)
                | Token::AssignOp(deno_ast::swc::ast::AssignOp::RShiftAssign) => {
                    angle_depth = angle_depth.saturating_sub(2);
                }
                Token::BinOp(BinOpToken::ZeroFillRShift)
                | Token::AssignOp(deno_ast::swc::ast::AssignOp::ZeroFillRShiftAssign) => {
                    angle_depth = angle_depth.saturating_sub(3);
                }
                Token::BinOp(BinOpToken::LogicalAnd | BinOpToken::LogicalOr) => {
                    angle_depth = 0;
                }
                _ => {}
            }
        }

        prev_token = Some(token);
    }

    Ok(())
}

pub fn strip(specifier: &Url, source: String) -> Result<String, String> {
    #[cfg(target_arch = "wasm32")]
    check_wasm_ts_complexity(&source, MAX_WASM_TS_NESTING_DEPTH)?;
    let original = source.clone();
    type_strip(specifier, source, TypeStripOptions { module: Some(true) })
        .map_err(|error| describe_error(specifier, &original, error.to_string()))
}

/// Returns a message for a failed strip, adding a position when it has none.
///
/// The stripper reports a position for the constructs it rejects, but a parse
/// failure is only `[InvalidSyntax] Syntax error`. Parsing the same source gives
/// a line, a column, and an excerpt. If the parser accepts the file, the syntax
/// is valid TypeScript that needs a transform, so the message says that instead
/// of leaving a bare "syntax error".
fn describe_error(specifier: &Url, source: &str, message: String) -> String {
    let positioned = format!(" at {specifier}:");
    if message.contains(&positioned) {
        return message;
    }
    let params = ParseParams {
        specifier: specifier.clone(),
        text: source.into(),
        media_type: MediaType::TypeScript,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    };
    match parse_module(params) {
        Err(diagnostic) => diagnostic.to_string(),
        Ok(_) => format!(
            "{message}; the file is valid TypeScript, so it uses syntax that type stripping cannot erase"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::strip;
    use url::Url;

    fn file_url(name: &str) -> Url {
        Url::parse(&format!("file:///work/{name}")).expect("valid test URL")
    }

    #[test]
    fn strips_erasable_typescript_and_preserves_line_and_column_positions() {
        let source = concat!(
            "import type { Foo } from \"./never-loaded.d.ts\";\n",
            "interface Box<T> { value: T }\n",
            "type Pair<T> = [T, T];\n",
            "const identity = <T,>(value: T): T => value;\n",
            "const boxed: Box<number> = { value: 42 as number satisfies number };\n",
            "const pair: Pair<number> = [boxed.value, identity(7)];\n",
            "export const total: number = pair[0]! + pair[1];\n",
        );
        let original_lines: Vec<&str> = source.lines().collect();
        let stripped = strip(&file_url("main.ts"), source.to_owned()).expect("strip erasable TS");
        let stripped_lines: Vec<&str> = stripped.lines().collect();

        assert_eq!(stripped_lines.len(), original_lines.len());
        // `import type` and `interface` and `type` are erased to spaces.
        assert!(
            stripped_lines[0].trim().is_empty(),
            "{:?}",
            stripped_lines[0]
        );
        assert!(
            stripped_lines[1].trim().is_empty(),
            "{:?}",
            stripped_lines[1]
        );
        assert!(
            stripped_lines[2].trim().is_empty(),
            "{:?}",
            stripped_lines[2]
        );
        // Column positions of retained runtime tokens stay aligned.
        let orig_col = original_lines[4].find("{ value:").expect("orig col");
        let strip_col = stripped_lines[4].find("{ value:").expect("strip col");
        assert_eq!(strip_col, orig_col);
        assert!(stripped_lines[6].starts_with("export const total"));
        assert!(!stripped_lines[6].contains(": number"));
    }

    #[test]
    fn reports_syntax_error_with_file_position_and_excerpt() {
        let url = file_url("broken.ts");
        let error = strip(&url, "const value: = 1;\n".to_owned()).expect_err("syntax error");
        assert!(error.contains("SyntaxError"), "{error}");
        assert!(error.contains("file:///work/broken.ts:1:"), "{error}");
        assert!(error.contains("const value: = 1;"), "{error}");
    }

    #[test]
    fn rejects_non_erasable_typescript_constructs() {
        let cases = [
            (
                "enum.ts",
                "enum Color { Red }\n",
                "enum is not supported in strip-only mode",
            ),
            (
                "namespace.ts",
                "namespace N { export const x = 1; }\n",
                "namespace declaration is not supported",
            ),
            (
                "parameter.ts",
                "class A { constructor(private x: number) {} }\n",
                "parameter property is not supported",
            ),
            (
                "equals.ts",
                "import value = require(\"./value.js\");\n",
                "import equals declaration is not supported",
            ),
            (
                "assignment.ts",
                "export = 1;\n",
                "export assignment is not supported",
            ),
            (
                "angle.ts",
                "const value = <number>1;\n",
                "angle-bracket syntax",
            ),
            (
                "decorator.ts",
                "function dec() {}\n@dec class A {}\n",
                "valid TypeScript",
            ),
        ];

        for (name, source, expected) in cases {
            let error = strip(&file_url(name), source.to_owned()).expect_err(name);
            assert!(error.contains(expected), "{name}: {error}");
        }
    }

    #[test]
    fn wasm_ts_complexity_guard_blocks_all_recursion_bypass_vectors() {
        use super::{
            MAX_WASM_TS_ANGLE_DEPTH, MAX_WASM_TS_CHAIN_DEPTH, MAX_WASM_TS_CONTROL_FLOW_DEPTH,
            MAX_WASM_TS_NESTING_DEPTH, MAX_WASM_TS_UNARY_STREAK, check_wasm_ts_complexity,
        };

        // 1. Delimiter nesting (`(`, `[`, `{`, `${`) and mismatched closer bypasses.
        let deep_parens = format!(
            "{}1{}",
            "(".repeat(MAX_WASM_TS_NESTING_DEPTH + 1),
            ")".repeat(MAX_WASM_TS_NESTING_DEPTH + 1)
        );
        let err = check_wasm_ts_complexity(&deep_parens, MAX_WASM_TS_NESTING_DEPTH).unwrap_err();
        assert!(err.contains("delimiter nesting"), "{err}");

        let mismatch_bypass = format!("{}{}{}", "(".repeat(120), "]".repeat(120), "(".repeat(20),);
        assert!(check_wasm_ts_complexity(&mismatch_bypass, MAX_WASM_TS_NESTING_DEPTH).is_err());

        let deep_tpl = format!(
            "{}1{}",
            "`${".repeat(MAX_WASM_TS_NESTING_DEPTH + 1),
            "}`".repeat(MAX_WASM_TS_NESTING_DEPTH + 1)
        );
        assert!(check_wasm_ts_complexity(&deep_tpl, MAX_WASM_TS_NESTING_DEPTH).is_err());

        // 2. Regex-literal desync: regexes containing quotes/parens must not break lexing
        // and must NOT suppress subsequent deep nesting checks.
        let regex_then_bomb = format!(
            "const r = /'(\"((((</;\n{}1{}",
            "(".repeat(MAX_WASM_TS_NESTING_DEPTH + 1),
            ")".repeat(MAX_WASM_TS_NESTING_DEPTH + 1)
        );
        assert!(check_wasm_ts_complexity(&regex_then_bomb, MAX_WASM_TS_NESTING_DEPTH).is_err());

        // 3. Angle-bracket generic nesting (`> 64`).
        let deep_generics = format!(
            "type Deep = {}number{};",
            "Box<".repeat(MAX_WASM_TS_ANGLE_DEPTH + 1),
            ">".repeat(MAX_WASM_TS_ANGLE_DEPTH + 1)
        );
        let err = check_wasm_ts_complexity(&deep_generics, MAX_WASM_TS_NESTING_DEPTH).unwrap_err();
        assert!(err.contains("angle-bracket"), "{err}");

        // 4. Consecutive unary/prefix operators (`> 64`).
        let deep_unary = format!("const x = {}1;", "!".repeat(MAX_WASM_TS_UNARY_STREAK + 1));
        let err = check_wasm_ts_complexity(&deep_unary, MAX_WASM_TS_NESTING_DEPTH).unwrap_err();
        assert!(err.contains("unary operator"), "{err}");

        let deep_keyword_unary = format!(
            "async function f(x: any) {{ return {}x; }}",
            "typeof void await ".repeat(MAX_WASM_TS_UNARY_STREAK / 3 + 2)
        );
        assert!(check_wasm_ts_complexity(&deep_keyword_unary, MAX_WASM_TS_NESTING_DEPTH).is_err());

        // 5. Chained right-associative / logical expression operators (`> 128`), including multiline.
        let deep_arrows = format!(
            "const f = {}1;",
            "a => ".repeat(MAX_WASM_TS_CHAIN_DEPTH + 1)
        );
        let err = check_wasm_ts_complexity(&deep_arrows, MAX_WASM_TS_NESTING_DEPTH).unwrap_err();
        assert!(err.contains("chained operator"), "{err}");

        let deep_assign_multiline = format!(
            "let x = 0;\n{}1;",
            "x =\n".repeat(MAX_WASM_TS_CHAIN_DEPTH + 1)
        );
        assert!(
            check_wasm_ts_complexity(&deep_assign_multiline, MAX_WASM_TS_NESTING_DEPTH).is_err()
        );

        let deep_ternary = format!(
            "const t = {}0;",
            "a ? b : ".repeat(MAX_WASM_TS_CHAIN_DEPTH + 1)
        );
        assert!(check_wasm_ts_complexity(&deep_ternary, MAX_WASM_TS_NESTING_DEPTH).is_err());

        let deep_exp = format!(
            "const p = {}2;",
            "2 ** ".repeat(MAX_WASM_TS_CHAIN_DEPTH + 1)
        );
        assert!(check_wasm_ts_complexity(&deep_exp, MAX_WASM_TS_NESTING_DEPTH).is_err());

        let deep_nullish = format!(
            "const n = {}1;",
            "a ?? ".repeat(MAX_WASM_TS_CHAIN_DEPTH + 1)
        );
        assert!(check_wasm_ts_complexity(&deep_nullish, MAX_WASM_TS_NESTING_DEPTH).is_err());

        // 6. Nested block-less control-flow prefixes (`> 64`), including `for (;;)` and `if (() => {})`.
        let deep_if = format!(
            "{}x = 1;",
            "if (c) ".repeat(MAX_WASM_TS_CONTROL_FLOW_DEPTH + 1)
        );
        let err = check_wasm_ts_complexity(&deep_if, MAX_WASM_TS_NESTING_DEPTH).unwrap_err();
        assert!(err.contains("control-flow"), "{err}");

        let deep_for = format!(
            "{}x = 1;",
            "for (let i = 0; i < 1; i++) ".repeat(MAX_WASM_TS_CONTROL_FLOW_DEPTH + 1)
        );
        assert!(check_wasm_ts_complexity(&deep_for, MAX_WASM_TS_NESTING_DEPTH).is_err());

        let deep_if_arrow_cond = format!(
            "{}x = 1;",
            "if (() => {}) ".repeat(MAX_WASM_TS_CONTROL_FLOW_DEPTH + 1)
        );
        assert!(check_wasm_ts_complexity(&deep_if_arrow_cond, MAX_WASM_TS_NESTING_DEPTH).is_err());
    }

    #[test]
    fn wasm_ts_complexity_guard_allows_idiomatic_typescript_without_false_positives() {
        use super::{MAX_WASM_TS_NESTING_DEPTH, check_wasm_ts_complexity};

        // Regexes, strings, comments, template expressions, right-shift / nested generics.
        let valid_complex = format!(
            concat!(
                "const r1 = /('\"(((((<)/g;\n",
                "const s = '{long_parens}'; /* {long_brackets} */ // {long_braces}\n",
                "const t = `${{r1.source}}` + `{long_parens}`;\n",
                "type DeepOk = Array<Array<Array<Map<string, (x: number) => Promise<void>>>>>;\n",
                "const z = 64 >> 2 >>> 1;\n",
                "const obj = {{ if: 1, try: 2, delete: 3 }};\n",
                "const v = obj.if + obj.try;\n",
            ),
            long_parens = "(".repeat(300),
            long_brackets = "[".repeat(300),
            long_braces = "{".repeat(300),
        );
        check_wasm_ts_complexity(&valid_complex, MAX_WASM_TS_NESTING_DEPTH)
            .expect("valid regex/generics");

        // Long semicolon-less declarations and assignments (ASI) and large object/array literals.
        let mut asi_lines = String::new();
        for i in 0..250 {
            asi_lines.push_str(&format!("const v{i}: number = {i}\n"));
            asi_lines.push_str(&format!("v{i} = v{i} ?? {i}\n"));
        }
        check_wasm_ts_complexity(&asi_lines, MAX_WASM_TS_NESTING_DEPTH).expect("ASI statements");

        // Many sequential `if (...) { ... }` blocks and `if (...) stmt;`, plus chained comparisons.
        let mut sequential_ctrl = String::new();
        for i in 0..200 {
            sequential_ctrl.push_str(&format!("if (a < {i} && b < {i}) {{ x = {i}; }}\n"));
            sequential_ctrl.push_str(&format!("if (x === {i}) y = {i};\n"));
        }
        check_wasm_ts_complexity(&sequential_ctrl, MAX_WASM_TS_NESTING_DEPTH)
            .expect("sequential if");
    }
}
