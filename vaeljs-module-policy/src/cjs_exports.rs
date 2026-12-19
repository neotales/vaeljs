//! Facade rendering and, behind `cjs-exports`, a static CommonJS export walk.
//!
//! Rendering has no parser dependency, so `--no-default-features` builds can
//! still emit a default-only facade. Named-export discovery uses
//! `deno_ast::parse_script` and is opt-in so this crate's default build stays
//! dependency-free.
//!
//! The walk records only static top-level keys. It does not evaluate the file,
//! does not enter nested functions, and does not fail the load when the source
//! does not parse: evaluation still throws that `SyntaxError`.

use std::collections::BTreeSet;
#[cfg(feature = "cjs-exports")]
use std::collections::HashMap;

/// Canonical relative re-export target resolved before reading child bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CjsReexportTarget {
    /// Canonical module key (for example, normalized virtual `npm://` URL).
    pub key: String,
    /// Declared byte length from the verified tree manifest.
    pub declared_bytes: u64,
}

/// Renders the ESM facade that loads a confined CommonJS module.
///
/// `virtual_url` is escaped as a JavaScript string literal. Names that are not
/// valid export identifiers — including `"default"`, `"__vael_cjs_exports"`,
/// `"__vael_read_cjs_export"`, `"__vael_require_npm"`, reserved words, and
/// non-IdentifierNames — are skipped. The default export is the live
/// `module.exports` object. Named exports are snapshots read through a guard
/// via collision-free local aliases (`const __vael_e0 = ...; export { __vael_e0
/// as <name> };`) so identifiers such as `"undefined"` and `"requireNpm"`
/// never collide with or shadow internal bindings.
///
/// The guard inspects own and custom-prototype descriptors via
/// `Object.getOwnPropertyDescriptor` (stopping before `Object.prototype` and
/// `Function.prototype`) so missing keys evaluate to `void 0` without reading
/// inherited `Object.prototype` properties, data properties return `desc.value`,
/// and throwing accessor getters (such as `pg.native`) evaluate to `void 0`
/// instead of failing module evaluation. Fatal errors from `requireNpm` remain
/// unguarded and propagate normally.
pub fn render_cjs_facade(virtual_url: &str, named_exports: &[String]) -> String {
    let mut out = String::new();
    out.push_str("import { requireNpm as __vael_require_npm } from \"vael-npm-cjs:runtime\";\n");
    let mut seen = BTreeSet::new();
    let mut valid = Vec::new();
    for name in named_exports {
        if !seen.insert(name.as_str()) {
            continue;
        }
        if !is_facade_export_name(name) {
            continue;
        }
        valid.push(name.as_str());
    }
    if valid.is_empty() {
        out.push_str("const __vael_cjs_exports = __vael_require_npm(");
        out.push_str(&js_string_literal(virtual_url));
        out.push_str(");\n");
        out.push_str("export default __vael_cjs_exports;\n");
        return out;
    }
    out.push_str(concat!(
        "const __vael_gopd = Object.getOwnPropertyDescriptor;\n",
        "const __vael_gpo = Object.getPrototypeOf;\n",
        "const __vael_has_own = Object.prototype.hasOwnProperty;\n",
        "const __vael_apply = Reflect.apply;\n",
        "const __vael_obj_proto = Object.prototype;\n",
        "const __vael_fn_proto = Function.prototype;\n",
        "const __vael_cjs_exports = __vael_require_npm(",
    ));
    out.push_str(&js_string_literal(virtual_url));
    out.push_str(");\n");
    out.push_str("export default __vael_cjs_exports;\n");
    out.push_str(
        concat!(
            "function __vael_read_cjs_export(mod, key) {\n",
            "  if (mod == null) return void 0;\n",
            "  const t = typeof mod;\n",
            "  if (t !== \"object\" && t !== \"function\") return void 0;\n",
            "  try {\n",
            "    let cur = mod;\n",
            "    for (let depth = 0; cur != null && cur !== __vael_obj_proto && cur !== __vael_fn_proto && depth < 64; depth += 1) {\n",
            "      const desc = __vael_gopd(cur, key);\n",
            "      if (desc !== void 0) {\n",
            "        if (__vael_apply(__vael_has_own, desc, [\"value\"])) return desc.value;\n",
            "        if (__vael_apply(__vael_has_own, desc, [\"get\"]) && typeof desc.get === \"function\") return __vael_apply(desc.get, mod, []);\n",
            "        return void 0;\n",
            "      }\n",
            "      cur = __vael_gpo(cur);\n",
            "    }\n",
            "    return void 0;\n",
            "  } catch (_err) {\n",
            "    return void 0;\n",
            "  }\n",
            "}\n",
        ),
    );
    for (idx, name) in valid.iter().enumerate() {
        out.push_str(&format!(
            "const __vael_e{idx} = __vael_read_cjs_export(__vael_cjs_exports, {});\n",
            js_string_literal(name)
        ));
        out.push_str(&format!("export {{ __vael_e{idx} as {name} }};\n"));
    }
    out
}

/// Renders the ESM facade that loads a confined JSON module.
///
/// `virtual_url` is escaped as a JavaScript string literal. The default export
/// is the parsed value.
pub fn render_json_facade(virtual_url: &str) -> String {
    let mut out = String::new();
    out.push_str("import { requireNpmJson } from \"vael-npm-cjs:runtime\";\n");
    out.push_str("const __vael_json_export = requireNpmJson(");
    out.push_str(&js_string_literal(virtual_url));
    out.push_str(");\n");
    out.push_str("export default __vael_json_export;\n");
    out
}

/// Returns whether `name` can be emitted as `export const <name>`.
///
/// Drops `"default"` (the facade's default export is the whole exports object),
/// the facade's own binding, reserved words, and strings that are not
/// IdentifierNames. QuickJS cannot import quoted export names, so `foo-bar`
/// is omitted rather than emitted as `export { "foo-bar" as "foo-bar" }`.
#[must_use]
pub fn is_facade_export_name(name: &str) -> bool {
    if name.is_empty()
        || name == "default"
        || name == "__vael_cjs_exports"
        || name == "__vael_read_cjs_export"
        || name == "__vael_require_npm"
        || is_reserved_word(name)
    {
        return false;
    }
    is_identifier_name(name)
}

/// Escapes `value` as a double-quoted JavaScript string literal.
///
/// Line terminators, including U+2028 and U+2029, are escaped so the literal
/// cannot break out of the generated module.
#[must_use]
pub fn js_string_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if c.is_control() => {
                out.push_str(&format!("\\u{:04x}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Maximum per-file source size accepted for CommonJS export scanning (2 MiB).
#[cfg(feature = "cjs-exports")]
pub const MAX_CJS_EXPORT_SOURCE_BYTES: usize = 2 * 1024 * 1024;
#[cfg(feature = "cjs-exports")]
const MAX_CJS_EXPORT_CHAIN_OPS: usize = 128;

/// Cheap linear pre-parse bound before `deno_ast` parses package bytes.
///
/// Tracks `delim_depth` (open `(`, `[`, `{`, `${`, and template literals),
/// `control_depth` (unbraced/chained control statements such as
/// `if`/`else if`/`while`/`for`/`with`/`do`/labels), and `active_chain_sum`
/// (the sum of expression chain operators across all open frames, including
/// postfix calls `f()()`, computed members `f[x][x]`, optional chaining `?.`,
/// tagged templates ``f`a` ``, unary/postfix `++`/`--`, prefix unary ops,
/// binary/logical/assignment/conditional/arrow chains, and TS generic `<...>`),
/// while ignoring string, template text, regex, and comment interiors. Enforces
/// `delim_depth + active_chain_sum + control_depth <= max_depth` on every
/// increment, while resetting only the top frame's chain on flat siblings (`;`,
/// `,`, ASI, and statement/declaration block closes), so large flat bundles pass
/// while any nested or postfix expression tree stays within `max_depth`.
#[cfg(feature = "cjs-exports")]
fn export_parse_within_limits(source: &str) -> bool {
    if source.len() > MAX_CJS_EXPORT_SOURCE_BYTES {
        return false;
    }
    structural_parse_within_limits(source, MAX_CJS_EXPORT_CHAIN_OPS, false, false)
}

#[cfg(feature = "cjs-exports")]
fn module_js_parse_within_limits(source: &str) -> bool {
    if source.len() > MAX_CJS_EXPORT_SOURCE_BYTES {
        return false;
    }
    structural_parse_within_limits(source, MAX_CJS_EXPORT_CHAIN_OPS, false, true)
}

#[cfg(feature = "cjs-exports")]
fn looks_like_ts_type_args(
    bytes: &[u8],
    start: usize,
    ts_generic_cache: &mut HashMap<usize, bool>,
) -> Result<bool, ()> {
    fn line_terminator_len(bytes: &[u8], i: usize) -> usize {
        match &bytes[i..] {
            [b'\n' | b'\r', ..] => 1,
            [0xe2, 0x80, 0xa8 | 0xa9, ..] => 3,
            _ => 0,
        }
    }

    fn skip_comment(bytes: &[u8], i: &mut usize) -> bool {
        if bytes.get(*i) != Some(&b'/') {
            return false;
        }
        match bytes.get(*i + 1) {
            Some(b'/') => {
                *i += 2;
                while *i < bytes.len() && line_terminator_len(bytes, *i) == 0 {
                    *i += 1;
                }
            }
            Some(b'*') => {
                *i += 2;
                while *i < bytes.len() {
                    if bytes[*i] == b'*' && bytes.get(*i + 1) == Some(&b'/') {
                        *i += 2;
                        return true;
                    }
                    *i += 1;
                }
            }
            _ => return false,
        }
        true
    }

    fn horizontal_space_len(bytes: &[u8], i: usize) -> usize {
        match &bytes[i..] {
            [b' ' | b'\t' | 0x0b | 0x0c, ..] => 1,
            [0xc2, 0xa0, ..] => 2,
            [0xe1, 0x9a, 0x80, ..]
            | [0xe2, 0x80, 0x80..=0x8a | 0xaf, ..]
            | [0xe2, 0x81, 0x9f, ..]
            | [0xe3, 0x80, 0x80, ..]
            | [0xef, 0xbb, 0xbf, ..] => 3,
            _ => 0,
        }
    }

    struct Frame {
        delim: u8,
        open_pos: usize,
        saw_expr_only: bool,
        prev_allows_unary_sign: bool,
    }
    impl Frame {
        fn new(delim: u8, open_pos: usize) -> Self {
            Self {
                delim,
                open_pos,
                saw_expr_only: false,
                prev_allows_unary_sign: true,
            }
        }
    }

    // Cache only exact openings: completed inner candidates survive an outer
    // failure. Every encountered '<' gets an answer on close or abort, so later
    // probes do not rescan failed suffixes. Overlap is bounded by MAX_DEPTH,
    // including follower trivia scans, keeping total work linear in source size.
    // Exceeding that cap rejects preflight rather than hiding deeply nested types.
    const MAX_DEPTH: usize = 256;
    let mut stack = vec![Frame::new(b'<', start - 1)];
    let mut i = start;
    let mut prev_was_dot = false;
    while i < bytes.len() {
        let b = bytes[i];
        if stack.last().is_some_and(|frame| frame.delim == b'`') {
            match b {
                b'\\' => i = (i + 2).min(bytes.len()),
                b'`' => {
                    stack.pop();
                    i += 1;
                }
                b'$' if bytes.get(i + 1) == Some(&b'{') => {
                    if stack.len() == MAX_DEPTH {
                        return Err(());
                    }
                    stack.push(Frame::new(b'$', i));
                    i += 2;
                }
                _ => i += 1,
            }
            continue;
        }
        let space_len = horizontal_space_len(bytes, i);
        if space_len > 0 {
            i += space_len;
            continue;
        }
        let terminator_len = line_terminator_len(bytes, i);
        if terminator_len > 0 {
            i += terminator_len;
            continue;
        }
        if skip_comment(bytes, &mut i) {
            continue;
        }
        let word_is_property = prev_was_dot;
        prev_was_dot = false;
        if b == b'.' {
            // A spread is one token, not a property-access dot.
            if bytes.get(i..i + 3) == Some(b"...") {
                i += 3;
            } else {
                prev_was_dot = true;
                i += 1;
            }
            continue;
        }
        // '=>' in a function type is not an angle-bracket close.
        if b == b'=' && bytes.get(i + 1) == Some(&b'>') {
            if let Some(frame) = stack.last_mut() {
                frame.prev_allows_unary_sign = true;
            }
            i += 2;
            continue;
        }
        if b == b';' && !stack.iter().any(|frame| frame.delim == b'{') {
            break;
        }
        if b.is_ascii_digit() {
            let radix = if b == b'0' {
                match bytes.get(i + 1) {
                    Some(b'x' | b'X') => Some(16),
                    Some(b'b' | b'B') => Some(2),
                    Some(b'o' | b'O') => Some(8),
                    _ => None,
                }
            } else {
                None
            };
            let mut is_integer = true;
            if let Some(radix) = radix {
                i += 2;
                while i < bytes.len() && (bytes[i] == b'_' || (bytes[i] as char).is_digit(radix)) {
                    i += 1;
                }
            } else {
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if bytes.get(i) == Some(&b'.') {
                    is_integer = false;
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                // Only decimal literals have exponents; the 'e' in 0xe
                // is a hex digit, so a following sign is a binary operator.
                if matches!(bytes.get(i), Some(b'e' | b'E')) {
                    is_integer = false;
                    i += 1;
                    if matches!(bytes.get(i), Some(b'+' | b'-')) {
                        i += 1;
                    }
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
            }
            if is_integer && bytes.get(i) == Some(&b'n') {
                i += 1;
            }
            if let Some(frame) = stack.last_mut() {
                frame.prev_allows_unary_sign = false;
            }
            continue;
        }
        if b.is_ascii_alphabetic() || matches!(b, b'_' | b'$') || b >= 0x80 {
            let word_start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || matches!(bytes[i], b'_' | b'$')
                    || (bytes[i] >= 0x80
                        && horizontal_space_len(bytes, i) == 0
                        && line_terminator_len(bytes, i) == 0))
            {
                i += 1;
            }
            let expression_only_keyword = matches!(
                &bytes[word_start..i],
                b"await"
                    | b"return"
                    | b"yield"
                    | b"throw"
                    | b"if"
                    | b"else"
                    | b"for"
                    | b"while"
                    | b"do"
                    | b"switch"
                    | b"case"
                    | b"break"
                    | b"continue"
                    | b"try"
                    | b"catch"
                    | b"finally"
                    | b"let"
                    | b"const"
                    | b"var"
                    | b"function"
                    | b"class"
                    | b"debugger"
                    | b"with"
                    | b"instanceof"
                    | b"delete"
                    | b"in"
            );
            if let Some(frame) = stack.last_mut()
                && frame.delim == b'<'
            {
                frame.prev_allows_unary_sign = false;
                if !word_is_property && expression_only_keyword {
                    frame.saw_expr_only = true;
                    break;
                }
            }
            continue;
        }
        if let Some(frame) = stack.last_mut()
            && frame.delim == b'<'
        {
            match b {
                b'+' | b'-' => {
                    frame.saw_expr_only |= !frame.prev_allows_unary_sign;
                    frame.prev_allows_unary_sign = false;
                }
                b'*' | b'/' | b'%' | b'^' | b'~' | b'!' | b'=' => {
                    frame.saw_expr_only = true;
                }
                b'|' | b'&' | b'?' => {
                    frame.saw_expr_only |= bytes.get(i + 1) == Some(&b);
                    frame.prev_allows_unary_sign = true;
                }
                b',' | b':' => frame.prev_allows_unary_sign = true,
                b'0'..=b'9' | b'\'' | b'"' | b'`' | b'(' | b'[' | b'{' | b'<' => {
                    frame.prev_allows_unary_sign = false;
                }
                _ => {}
            }
        }
        if b == b'<' && matches!(bytes.get(i + 1), Some(b'=' | b'<')) {
            if let Some(frame) = stack.last_mut()
                && frame.delim == b'<'
            {
                frame.saw_expr_only = true;
            }
            i += 2;
            continue;
        }
        match b {
            b'(' | b'[' | b'{' | b'<' | b'`' => {
                if stack.len() == MAX_DEPTH {
                    return Err(());
                }
                stack.push(Frame::new(b, i));
            }
            b')' | b']' | b'}' => {
                let wanted = match b {
                    b')' => b'(',
                    b']' => b'[',
                    _ if stack.last().is_some_and(|frame| frame.delim == b'$') => b'$',
                    _ => b'{',
                };
                if !stack.last().is_some_and(|frame| frame.delim == wanted) {
                    break;
                }
                stack.pop();
                if let Some(frame) = stack.last_mut() {
                    frame.prev_allows_unary_sign = false;
                }
            }
            b'>' if stack.last().is_some_and(|frame| frame.delim == b'<') => {
                if let Some(frame) = stack.pop() {
                    let mut j = i + 1;
                    while j < bytes.len() {
                        let space_len = horizontal_space_len(bytes, j);
                        if space_len > 0 {
                            j += space_len;
                        } else if !skip_comment(bytes, &mut j) {
                            break;
                        }
                    }
                    let valid_follower = j == bytes.len()
                        || line_terminator_len(bytes, j) > 0
                        || matches!(
                            bytes[j],
                            b'(' | b'`'
                                | b'.'
                                | b','
                                | b')'
                                | b']'
                                | b'}'
                                | b';'
                                | b'?'
                                | b':'
                                | b'='
                                | b'>'
                                | b'|'
                                | b'&'
                                | b'/'
                                | b'*'
                                | b'+'
                                | b'-'
                                | b'%'
                                | b'^'
                                | b'!'
                                | b'<'
                        );
                    let is_valid = !frame.saw_expr_only && valid_follower;
                    ts_generic_cache.insert(frame.open_pos, is_valid);
                    if stack.is_empty() {
                        return Ok(is_valid);
                    }
                    if let Some(parent) = stack.last_mut() {
                        parent.prev_allows_unary_sign = false;
                    }
                }
            }
            b'\'' | b'"' => {
                let quote = b;
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i = (i + if bytes[i] == b'\\' { 2 } else { 1 }).min(bytes.len());
                }
                if i == bytes.len() {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    for frame in stack {
        if frame.delim == b'<' {
            ts_generic_cache.insert(frame.open_pos, false);
        }
    }
    Ok(false)
}

#[cfg(feature = "cjs-exports")]
pub(crate) fn structural_parse_within_limits(
    source: &str,
    max_depth: usize,
    is_ts: bool,
    is_module: bool,
) -> bool {
    use std::borrow::Cow;

    let source = strip_bom_and_shebang(source);
    let bytes = source.as_bytes();
    let len = bytes.len();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum BraceRole {
        Block {
            ctrl_body: Option<StmtMode>,
            is_switch: bool,
        },
        FnBody {
            is_expr: bool,
            is_async: bool,
            is_gen: bool,
        },
        Class {
            is_expr: bool,
        },
        ArrowBody {
            is_async: bool,
        },
        Object,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum DelimKind {
        Paren {
            header: Option<CtrlHeader>,
            for_semis: usize,
            is_do_while_cond: bool,
            is_switch_cond: bool,
            was_postfix: bool,
            is_async_arrow_candidate: bool,
            is_method_params: bool,
        },
        Bracket {
            was_postfix: bool,
        },
        Brace {
            role: BraceRole,
        },
        TemplateBrace,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum StmtMode {
        IfCons,
        IfDoneCons,
        IfElse,
        SingleBody,
        DoBody,
        DoAfterWhile,
    }

    #[derive(Clone, Copy, Default)]
    struct ExprState {
        chain_ops: usize,
        max_sibling_depth: usize,
        ternary_depth: usize,
        ts_ternary_depth: usize,
        angle_depth: usize,
        pending_case: bool,
        pending_fn_decl: bool,
        pending_fn_expr: bool,
        pending_fn_async: bool,
        pending_fn_gen: bool,
        pending_async_generics: bool,
        pending_async_after_generics: bool,
        async_arrow_params_done: bool,
        async_arrow_ident_done: bool,
        saw_member_sep: bool,
        pending_class_count: usize,
        outermost_class_is_decl: bool,
        in_ts_type: bool,
    }

    #[derive(Clone, Copy)]
    enum Frame {
        Root(ExprState),
        Delim {
            kind: DelimKind,
            expr: ExprState,
        },
        Stmt(StmtMode),
        TemplateLit {
            was_tagged: bool,
            max_expr_depth: usize,
        },
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum CtrlHeader {
        If,
        Single,
        For,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum CtrlBody {
        IfCons,
        IfElse,
        Single,
        Do,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum PrevPos {
        StmtStart,
        AfterExpr,
        AfterReturn,
        AfterBreak,
        AfterYield,
        AfterDot,
        AfterOptionalChain,
        AfterOpenDelim,
        AfterOp,
        AfterIncDec,
        AfterTsOp,
        AfterQuestion,
        AfterStmtKeyword,
        AfterBlockKeyword,
        AfterDeclKeyword,
        AfterArrow,
        AfterArrowBody,
        AfterCtrlHeader,
        AfterCtrlParenClose,
        AfterNormalParenClose,
        AfterComma,
        AfterColon,
        AfterGt,
    }

    struct ParseGuard {
        stack: Vec<Frame>,
        concise_arrows: Vec<(usize, usize, bool)>,
        delim_depth: usize,
        control_depth: usize,
        active_chain_sum: usize,
        max_depth: usize,
    }

    impl ParseGuard {
        fn new(max_depth: usize) -> Self {
            let mut stack = Vec::with_capacity(32);
            stack.push(Frame::Root(ExprState::default()));
            Self {
                stack,
                concise_arrows: Vec::new(),
                delim_depth: 0,
                control_depth: 0,
                active_chain_sum: 0,
                max_depth,
            }
        }

        #[inline]
        fn within_budget(&self) -> bool {
            self.delim_depth
                .saturating_add(self.active_chain_sum)
                .saturating_add(self.control_depth)
                <= self.max_depth
        }

        fn push_frame(&mut self, frame: Frame) -> bool {
            match frame {
                Frame::Delim { ref expr, .. } => {
                    self.delim_depth += 1;
                    self.active_chain_sum += expr.chain_ops;
                }
                Frame::TemplateLit { .. } => {
                    self.delim_depth += 1;
                }
                Frame::Stmt(_) => {
                    self.control_depth += 1;
                }
                Frame::Root(_) => {}
            }
            self.stack.push(frame);
            self.within_budget()
        }

        fn pop_frame(&mut self) -> Option<Frame> {
            let idx = self.stack.len().checked_sub(1)?;
            let frame = self.stack.pop()?;
            match frame {
                Frame::Delim { ref expr, .. } => {
                    self.delim_depth -= 1;
                    self.active_chain_sum -= expr.chain_ops;
                    while self.concise_arrows.last().is_some_and(|e| e.0 >= idx) {
                        self.concise_arrows.pop();
                    }
                }
                Frame::TemplateLit { .. } => {
                    self.delim_depth -= 1;
                }
                Frame::Stmt(_) => {
                    self.control_depth -= 1;
                }
                Frame::Root(_) => {}
            }
            Some(frame)
        }

        fn current_delim_kind(&self) -> Option<DelimKind> {
            for frame in self.stack.iter().rev() {
                match frame {
                    Frame::Delim { kind, .. } => return Some(*kind),
                    Frame::Root(_) => return None,
                    Frame::Stmt(_) | Frame::TemplateLit { .. } => {}
                }
            }
            None
        }

        fn is_in_object(&self) -> bool {
            matches!(
                self.current_delim_kind(),
                Some(DelimKind::Brace {
                    role: BraceRole::Object,
                })
            )
        }

        fn in_switch_body(&self) -> bool {
            matches!(
                self.current_delim_kind(),
                Some(DelimKind::Brace {
                    role: BraceRole::Block {
                        is_switch: true,
                        ..
                    },
                })
            )
        }

        fn in_async_scope(&self) -> bool {
            for (idx, frame) in self.stack.iter().enumerate().rev() {
                match frame {
                    Frame::Root(_) => {
                        return self
                            .concise_arrows
                            .last()
                            .is_some_and(|e| e.0 == idx && e.2);
                    }
                    Frame::Delim { kind, .. } => {
                        if let Some(&(_, _, is_async)) =
                            self.concise_arrows.last().filter(|e| e.0 == idx)
                        {
                            return is_async;
                        }
                        match kind {
                            DelimKind::Brace {
                                role:
                                    BraceRole::FnBody { is_async, .. }
                                    | BraceRole::ArrowBody { is_async },
                            } => return *is_async,
                            DelimKind::Brace {
                                role: BraceRole::Class { .. },
                            } => return false,
                            DelimKind::Brace {
                                role: BraceRole::Block { .. } | BraceRole::Object,
                            }
                            | DelimKind::Paren { .. }
                            | DelimKind::Bracket { .. }
                            | DelimKind::TemplateBrace => {}
                        }
                    }
                    Frame::Stmt(_) | Frame::TemplateLit { .. } => {}
                }
            }
            false
        }

        fn in_generator_scope(&self) -> bool {
            for (idx, frame) in self.stack.iter().enumerate().rev() {
                match frame {
                    Frame::Root(_) => return false,
                    Frame::Delim { kind, .. } => {
                        if self.concise_arrows.last().is_some_and(|e| e.0 == idx) {
                            return false;
                        }
                        match kind {
                            DelimKind::Brace {
                                role: BraceRole::FnBody { is_gen, .. },
                            } => return *is_gen,
                            DelimKind::Brace {
                                role: BraceRole::ArrowBody { .. } | BraceRole::Class { .. },
                            } => return false,
                            DelimKind::Brace {
                                role: BraceRole::Block { .. } | BraceRole::Object,
                            }
                            | DelimKind::Paren { .. }
                            | DelimKind::Bracket { .. }
                            | DelimKind::TemplateBrace => {}
                        }
                    }
                    Frame::Stmt(_) | Frame::TemplateLit { .. } => {}
                }
            }
            false
        }

        fn clear_transient_async_arrow(&mut self) {
            let expr = self.top_expr_mut();
            expr.async_arrow_ident_done = false;
            expr.pending_async_after_generics = false;
            if !expr.in_ts_type {
                expr.async_arrow_params_done = false;
            }
        }

        fn top_expr_idx(&self) -> usize {
            for (idx, frame) in self.stack.iter().enumerate().rev() {
                match frame {
                    Frame::Root(_) | Frame::Delim { .. } => return idx,
                    Frame::Stmt(_) | Frame::TemplateLit { .. } => {}
                }
            }
            unreachable!("Root frame is always present")
        }

        fn top_expr(&self) -> &ExprState {
            for frame in self.stack.iter().rev() {
                match frame {
                    Frame::Root(expr) | Frame::Delim { expr, .. } => return expr,
                    Frame::Stmt(_) | Frame::TemplateLit { .. } => {}
                }
            }
            unreachable!("Root frame is always present")
        }

        fn top_expr_mut(&mut self) -> &mut ExprState {
            for frame in self.stack.iter_mut().rev() {
                match frame {
                    Frame::Root(expr) | Frame::Delim { expr, .. } => return expr,
                    Frame::Stmt(_) | Frame::TemplateLit { .. } => {}
                }
            }
            unreachable!("Root frame is always present")
        }

        fn bump_chain(&mut self, add_ternary: bool) -> bool {
            let expr = self.top_expr_mut();
            expr.chain_ops += 1;
            if add_ternary {
                expr.ternary_depth += 1;
            }
            self.active_chain_sum += 1;
            self.within_budget()
        }

        fn inherit_child_depth(&mut self, add: usize) -> bool {
            if add == 0 {
                return true;
            }
            self.top_expr_mut().chain_ops += add;
            self.active_chain_sum += add;
            self.within_budget()
        }

        fn reset_statement_chain(&mut self) {
            let frame_idx = self.top_expr_idx();
            while self.concise_arrows.last().is_some_and(|e| e.0 >= frame_idx) {
                self.concise_arrows.pop();
            }
            let removed = {
                let expr = self.top_expr_mut();
                let removed = expr.chain_ops;
                expr.chain_ops = 0;
                expr.max_sibling_depth = 0;
                expr.ternary_depth = 0;
                expr.ts_ternary_depth = 0;
                expr.angle_depth = 0;
                expr.pending_case = false;
                expr.pending_fn_decl = false;
                expr.pending_fn_expr = false;
                expr.pending_fn_async = false;
                expr.pending_fn_gen = false;
                expr.pending_async_generics = false;
                expr.pending_async_after_generics = false;
                expr.async_arrow_params_done = false;
                expr.async_arrow_ident_done = false;
                expr.saw_member_sep = false;
                expr.pending_class_count = 0;
                expr.outermost_class_is_decl = false;
                expr.in_ts_type = false;
                removed
            };
            self.active_chain_sum -= removed;
        }

        fn reset_comma_chain(&mut self) {
            let frame_idx = self.top_expr_idx();
            // A type-argument comma does not end the enclosing arrow expression.
            if self.top_expr().angle_depth == 0 {
                while self.concise_arrows.last().is_some_and(|e| e.0 >= frame_idx) {
                    self.concise_arrows.pop();
                }
            }
            let old = {
                let expr = self.top_expr_mut();
                let old = expr.chain_ops;
                expr.max_sibling_depth = expr.max_sibling_depth.max(old);
                expr.chain_ops = expr.angle_depth;
                if expr.angle_depth == 0 {
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.pending_async_generics = false;
                }
                expr.pending_async_after_generics = false;
                if !expr.in_ts_type {
                    expr.async_arrow_params_done = false;
                }
                expr.async_arrow_ident_done = false;
                expr.saw_member_sep = false;
                expr.pending_fn_decl = false;
                expr.pending_fn_expr = false;
                expr.pending_fn_async = false;
                expr.pending_fn_gen = false;
                old
            };
            let new = self.top_expr().chain_ops;
            self.active_chain_sum = self.active_chain_sum + new - old;
            let _ = self.within_budget();
        }

        fn can_asi(
            &self,
            saw_newline: bool,
            prev_pos: PrevPos,
            is_stmt_keyword: bool,
            is_ts: bool,
        ) -> bool {
            let asi_prev = matches!(
                prev_pos,
                PrevPos::AfterExpr
                    | PrevPos::AfterReturn
                    | PrevPos::AfterBreak
                    | PrevPos::AfterYield
                    | PrevPos::AfterArrowBody
                    | PrevPos::AfterNormalParenClose
            ) || (prev_pos == PrevPos::AfterGt && is_stmt_keyword);
            let asi_container = matches!(
                self.current_delim_kind(),
                None | Some(DelimKind::Brace {
                    role: BraceRole::Block { .. }
                        | BraceRole::FnBody { .. }
                        | BraceRole::Class { .. }
                        | BraceRole::ArrowBody { .. },
                })
            ) || (is_ts
                && self.is_in_object()
                && self.top_expr().ternary_depth == 0
                && self.top_expr().angle_depth == 0);
            saw_newline && asi_prev && asi_container
        }

        fn finish_unbraced_stmts(&mut self) {
            while let Some(Frame::Stmt(mode)) = self.stack.last().copied() {
                match mode {
                    StmtMode::IfCons => {
                        if let Some(Frame::Stmt(top)) = self.stack.last_mut() {
                            *top = StmtMode::IfDoneCons;
                        }
                        break;
                    }
                    StmtMode::DoBody => {
                        if let Some(Frame::Stmt(top)) = self.stack.last_mut() {
                            *top = StmtMode::DoAfterWhile;
                        }
                        break;
                    }
                    StmtMode::IfDoneCons
                    | StmtMode::IfElse
                    | StmtMode::SingleBody
                    | StmtMode::DoAfterWhile => {
                        self.pop_frame();
                    }
                }
            }
        }

        fn pop_done_if_not_else(&mut self, is_else: bool) {
            while matches!(self.stack.last(), Some(Frame::Stmt(StmtMode::IfDoneCons))) && !is_else {
                self.pop_frame();
                self.finish_unbraced_stmts();
            }
        }

        fn pop_do_wait_if_not_while(&mut self, is_while: bool) {
            if !is_while && matches!(self.stack.last(), Some(Frame::Stmt(StmtMode::DoAfterWhile))) {
                self.pop_frame();
                self.finish_unbraced_stmts();
            }
        }
    }

    let mut guard = ParseGuard::new(max_depth);
    let mut pending_header: Option<CtrlHeader> = None;
    let mut pending_body: Option<CtrlBody> = None;
    let mut pending_switch_header = false;
    let mut pending_switch_body = false;
    let mut fn_params_pending = false;
    let mut prev_was_async_decl = false;
    let mut prev_was_async = false;
    let mut pending_obj_modifier = false;
    let mut after_export = false;
    let mut after_export_default = false;
    let mut prev_was_as = false;
    let mut prev_was_class_modifier = false;
    let mut prev_pos = PrevPos::StmtStart;
    let mut prev_stmt_start_ident = false;
    let mut saw_newline = true;
    let mut i = 0usize;
    let mut ts_generic_cache = HashMap::new();

    #[inline]
    fn line_terminator_len(bytes: &[u8], idx: usize) -> usize {
        match bytes[idx] {
            b'\n' => 1,
            b'\r' => {
                if bytes.get(idx + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                }
            }
            0xE2 if bytes.get(idx + 1) == Some(&0x80)
                && matches!(bytes.get(idx + 2), Some(0xA8 | 0xA9)) =>
            {
                3
            }
            _ => 0,
        }
    }

    #[inline]
    fn is_js_line_terminator(ch: char) -> bool {
        matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
    }

    #[inline]
    fn is_js_irregular_whitespace(ch: char) -> bool {
        matches!(
            ch,
            '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200B}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
        )
    }

    #[inline]
    fn scan_ident_unicode_escape(
        bytes: &[u8],
        pos: usize,
        is_start: bool,
    ) -> Option<(Option<char>, usize)> {
        if bytes.get(pos) != Some(&b'\\') || bytes.get(pos + 1) != Some(&b'u') {
            return None;
        }
        let (val, next_pos) = if bytes.get(pos + 2) == Some(&b'{') {
            let mut k = pos + 3;
            let mut val: u32 = 0;
            let mut saw_digit = false;
            while let Some(&b) = bytes.get(k) {
                let Some(digit) = (b as char).to_digit(16) else {
                    break;
                };
                saw_digit = true;
                val = val.saturating_mul(16).saturating_add(digit);
                k += 1;
            }
            if !saw_digit || val > 0x10_FFFF || bytes.get(k) != Some(&b'}') {
                return None;
            }
            (val, k + 1)
        } else {
            let hex = bytes.get(pos + 2..pos + 6)?;
            let mut val: u32 = 0;
            for &b in hex {
                let digit = (b as char).to_digit(16)?;
                val = (val << 4) | digit;
            }
            (val, pos + 6)
        };
        let ch = char::from_u32(val);
        if let Some(c) = ch {
            let valid = if c.is_ascii() {
                if is_start {
                    c.is_ascii_alphabetic() || c == '_' || c == '$'
                } else {
                    c.is_ascii_alphanumeric() || c == '_' || c == '$'
                }
            } else {
                !is_js_line_terminator(c) && !is_js_irregular_whitespace(c)
            };
            if !valid {
                return None;
            }
        }
        Some((ch, next_pos))
    }

    let peek_next_non_ws_byte = |mut pos: usize| -> Option<u8> {
        while pos < len {
            let b = bytes[pos];
            if matches!(b, b' ' | b'\t' | b'\x0B' | b'\x0C') {
                pos += 1;
                continue;
            }
            let lt = line_terminator_len(bytes, pos);
            if lt > 0 {
                pos += lt;
                continue;
            }
            if b >= 0x80 {
                let ch = source[pos..].chars().next()?;
                if is_js_irregular_whitespace(ch) {
                    pos += ch.len_utf8();
                    continue;
                }
            }
            return Some(b);
        }
        None
    };

    let skip_line_comment = |mut pos: usize| -> usize {
        while pos < len && line_terminator_len(bytes, pos) == 0 {
            if bytes[pos] < 0x80 {
                pos += 1;
            } else {
                pos += source[pos..].chars().next().map_or(1, char::len_utf8);
            }
        }
        pos
    };

    let scan_regex_end = |bytes: &[u8], start: usize| -> Option<usize> {
        let mut j = start + 1;
        let mut in_class = false;
        while j < bytes.len() {
            if line_terminator_len(bytes, j) > 0 {
                return None;
            }
            let b = bytes[j];
            if b == b'\\' {
                j += 1;
                if j >= bytes.len() || line_terminator_len(bytes, j) > 0 {
                    return None;
                }
                if bytes[j] < 0x80 {
                    j += 1;
                } else {
                    j += source[j..].chars().next().map_or(1, char::len_utf8);
                }
                continue;
            }
            if b == b'[' {
                in_class = true;
                j += 1;
            } else if b == b']' && in_class {
                in_class = false;
                j += 1;
            } else if b == b'/' && !in_class {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                    j += 1;
                }
                return Some(j);
            } else if b < 0x80 {
                j += 1;
            } else {
                j += source[j..].chars().next().map_or(1, char::len_utf8);
            }
        }
        None
    };

    let take_pending_body = |guard: &mut ParseGuard, pending_body: &mut Option<CtrlBody>| -> bool {
        if let Some(body) = pending_body.take() {
            let mode = match body {
                CtrlBody::IfCons => StmtMode::IfCons,
                CtrlBody::IfElse => StmtMode::IfElse,
                CtrlBody::Single => StmtMode::SingleBody,
                CtrlBody::Do => StmtMode::DoBody,
            };
            if !guard.push_frame(Frame::Stmt(mode)) {
                return false;
            }
        } else {
            guard.pop_done_if_not_else(false);
            guard.pop_do_wait_if_not_while(false);
        }
        true
    };

    while i < len {
        // Template literal body mode.
        if matches!(guard.stack.last(), Some(Frame::TemplateLit { .. })) {
            let b = bytes[i];
            if b == b'\\' {
                i += 1;
                if i < len {
                    if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                        i += 2;
                    } else if bytes[i] < 0x80 {
                        i += 1;
                    } else {
                        i += source[i..].chars().next().map_or(1, char::len_utf8);
                    }
                }
                continue;
            }
            if b == b'$' && bytes.get(i + 1) == Some(&b'{') {
                if !guard.push_frame(Frame::Delim {
                    kind: DelimKind::TemplateBrace,
                    expr: ExprState::default(),
                }) {
                    return false;
                }
                pending_header = None;
                pending_body = None;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                prev_pos = PrevPos::AfterOpenDelim;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 2;
                continue;
            }
            if b == b'`' {
                if let Some(Frame::TemplateLit {
                    was_tagged,
                    max_expr_depth,
                }) = guard.pop_frame()
                {
                    let add = if was_tagged {
                        max_expr_depth
                    } else {
                        1 + max_expr_depth
                    };
                    if !guard.inherit_child_depth(add) {
                        return false;
                    }
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterExpr;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
                continue;
            }
            if b < 0x80 {
                i += 1;
            } else {
                i += source[i..].chars().next().map_or(1, char::len_utf8);
            }
            continue;
        }

        let b = bytes[i];
        // Whitespace and ECMAScript line terminators (\n, \r, \u{2028}, \u{2029}).
        if b == b' ' || b == b'\t' || b == b'\x0B' || b == b'\x0C' {
            i += 1;
            continue;
        }
        let lt_len = line_terminator_len(bytes, i);
        if lt_len > 0 {
            saw_newline = true;
            i += lt_len;
            continue;
        }
        if b >= 0x80
            && let Some(ch) = source[i..].chars().next()
            && is_js_irregular_whitespace(ch)
        {
            i += ch.len_utf8();
            continue;
        }
        // Comments (line, block, and Annex-B HTML open/close comments).
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i = skip_line_comment(i + 2);
            continue;
        }
        if b == b'<'
            && bytes.get(i + 1) == Some(&b'!')
            && bytes.get(i + 2) == Some(&b'-')
            && bytes.get(i + 3) == Some(&b'-')
        {
            i = skip_line_comment(i + 4);
            continue;
        }
        if saw_newline
            && b == b'-'
            && bytes.get(i + 1) == Some(&b'-')
            && bytes.get(i + 2) == Some(&b'>')
        {
            i = skip_line_comment(i + 3);
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i < len {
                if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    i += 2;
                    break;
                }
                let lt = line_terminator_len(bytes, i);
                if lt > 0 {
                    saw_newline = true;
                    i += lt;
                } else if bytes[i] < 0x80 {
                    i += 1;
                } else {
                    i += source[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            continue;
        }
        // Quoted strings.
        if b == b'\'' || b == b'"' {
            let quote = b;
            i += 1;
            while i < len {
                let c = bytes[i];
                if c == quote || c == b'\n' || c == b'\r' {
                    if c == quote {
                        i += 1;
                    }
                    break;
                }
                if c == b'\\' {
                    i += 1;
                    if i < len {
                        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                            i += 2;
                        } else if bytes[i] < 0x80 {
                            i += 1;
                        } else {
                            i += source[i..].chars().next().map_or(1, char::len_utf8);
                        }
                    }
                    continue;
                }
                if c < 0x80 {
                    i += 1;
                } else {
                    i += source[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            if let Some(body) = pending_body.take() {
                let mode = match body {
                    CtrlBody::IfCons => StmtMode::IfCons,
                    CtrlBody::IfElse => StmtMode::IfElse,
                    CtrlBody::Single => StmtMode::SingleBody,
                    CtrlBody::Do => StmtMode::DoBody,
                };
                if !guard.push_frame(Frame::Stmt(mode)) {
                    return false;
                }
            } else {
                guard.pop_done_if_not_else(false);
                guard.pop_do_wait_if_not_while(false);
                if guard.can_asi(saw_newline, prev_pos, false, is_ts) {
                    guard.reset_statement_chain();
                    guard.finish_unbraced_stmts();
                }
            }
            if saw_newline && (prev_was_class_modifier || pending_obj_modifier) {
                guard.top_expr_mut().pending_fn_async = false;
            }
            pending_switch_header = false;
            pending_switch_body = false;
            fn_params_pending = false;
            prev_was_async_decl = false;
            prev_was_async = false;
            pending_obj_modifier = false;
            after_export = false;
            after_export_default = false;
            prev_was_as = false;
            prev_was_class_modifier = false;
            guard.clear_transient_async_arrow();
            prev_pos = PrevPos::AfterExpr;
            prev_stmt_start_ident = false;
            saw_newline = false;
            continue;
        }
        // Template literal start (or tagged template).
        if b == b'`' {
            let is_tagged = matches!(
                prev_pos,
                PrevPos::AfterExpr | PrevPos::AfterNormalParenClose | PrevPos::AfterGt
            );
            if is_tagged && !guard.bump_chain(false) {
                return false;
            }
            if !take_pending_body(&mut guard, &mut pending_body) {
                return false;
            }
            if !guard.push_frame(Frame::TemplateLit {
                was_tagged: is_tagged,
                max_expr_depth: 0,
            }) {
                return false;
            }
            pending_switch_header = false;
            pending_switch_body = false;
            fn_params_pending = false;
            prev_was_async_decl = false;
            prev_was_async = false;
            pending_obj_modifier = false;
            after_export = false;
            after_export_default = false;
            prev_was_as = false;
            prev_was_class_modifier = false;
            guard.clear_transient_async_arrow();
            prev_stmt_start_ident = false;
            saw_newline = false;
            i += 1;
            continue;
        }

        // Regex literal check before `/` operator.
        // Only unambiguous non-value positions where ECMAScript grammar makes binary division `/`
        // syntactically impossible allow a regex literal; never after `>`, `)`, `]`, `}`, `++`,
        // `--`, identifiers, or any contextual keyword.
        let in_asi_container = matches!(
            guard.current_delim_kind(),
            None | Some(DelimKind::Brace {
                role: BraceRole::Block { .. }
                    | BraceRole::FnBody { .. }
                    | BraceRole::Class { .. }
                    | BraceRole::ArrowBody { .. },
            })
        );
        let regex_allowed = matches!(
            prev_pos,
            PrevPos::StmtStart
                | PrevPos::AfterOpenDelim
                | PrevPos::AfterComma
                | PrevPos::AfterQuestion
                | PrevPos::AfterColon
                | PrevPos::AfterArrow
                | PrevPos::AfterOp
                | PrevPos::AfterReturn
                | PrevPos::AfterStmtKeyword
                | PrevPos::AfterCtrlParenClose
        ) || (prev_pos == PrevPos::AfterYield
            && (!saw_newline || (pending_body.is_none() && in_asi_container)));
        if b == b'/'
            && regex_allowed
            && let Some(end) = scan_regex_end(bytes, i)
        {
            if pending_body.is_none()
                && saw_newline
                && matches!(prev_pos, PrevPos::AfterReturn | PrevPos::AfterYield)
                && in_asi_container
            {
                guard.reset_statement_chain();
                guard.finish_unbraced_stmts();
            }
            if !take_pending_body(&mut guard, &mut pending_body) {
                return false;
            }
            pending_switch_header = false;
            pending_switch_body = false;
            fn_params_pending = false;
            prev_was_async_decl = false;
            prev_was_async = false;
            pending_obj_modifier = false;
            after_export = false;
            after_export_default = false;
            prev_was_as = false;
            prev_was_class_modifier = false;
            guard.clear_transient_async_arrow();
            prev_pos = PrevPos::AfterExpr;
            prev_stmt_start_ident = false;
            saw_newline = false;
            i = end;
            continue;
        }

        // Numeric literal (hex, binary, octal, legacy octal, decimal with at most one `.`,
        // optional exponent `[eE][+-]?\d+`, `_` separators, and optional `n` BigInt suffix).
        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            if let Some(body) = pending_body.take() {
                let mode = match body {
                    CtrlBody::IfCons => StmtMode::IfCons,
                    CtrlBody::IfElse => StmtMode::IfElse,
                    CtrlBody::Single => StmtMode::SingleBody,
                    CtrlBody::Do => StmtMode::DoBody,
                };
                if !guard.push_frame(Frame::Stmt(mode)) {
                    return false;
                }
            } else {
                guard.pop_done_if_not_else(false);
                guard.pop_do_wait_if_not_while(false);
                if guard.can_asi(saw_newline, prev_pos, false, is_ts) {
                    guard.reset_statement_chain();
                    guard.finish_unbraced_stmts();
                }
            }
            if b == b'.' {
                // Leading dot `.5...`
                i += 1;
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if i < len
                    && (bytes[i] == b'e' || bytes[i] == b'E')
                    && (bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
                        || (bytes.get(i + 1).is_some_and(|c| *c == b'+' || *c == b'-')
                            && bytes.get(i + 2).is_some_and(u8::is_ascii_digit)))
                {
                    i += 1;
                    if bytes[i] == b'+' || bytes[i] == b'-' {
                        i += 1;
                    }
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
            } else if b == b'0'
                && matches!(
                    bytes.get(i + 1),
                    Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
                )
            {
                let prefix = bytes[i + 1];
                i += 2;
                while i < len {
                    let c = bytes[i];
                    let ok = match prefix {
                        b'x' | b'X' => c.is_ascii_hexdigit() || c == b'_',
                        b'b' | b'B' => matches!(c, b'0' | b'1' | b'_'),
                        _ => matches!(c, b'0'..=b'7' | b'_'),
                    };
                    if ok {
                        i += 1;
                    } else {
                        break;
                    }
                }
                if bytes.get(i) == Some(&b'n') {
                    i += 1;
                }
            } else {
                let start = i;
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                let is_legacy_octal = b == b'0'
                    && i - start > 1
                    && bytes[start + 1..i].iter().all(|c| matches!(c, b'0'..=b'7'));
                if !is_legacy_octal {
                    let mut had_dot = false;
                    if bytes.get(i) == Some(&b'.') {
                        had_dot = true;
                        i += 1;
                        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    }
                    let mut had_exp = false;
                    if i < len
                        && (bytes[i] == b'e' || bytes[i] == b'E')
                        && (bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
                            || (bytes.get(i + 1).is_some_and(|c| *c == b'+' || *c == b'-')
                                && bytes.get(i + 2).is_some_and(u8::is_ascii_digit)))
                    {
                        had_exp = true;
                        i += 1;
                        if bytes[i] == b'+' || bytes[i] == b'-' {
                            i += 1;
                        }
                        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    }
                    if !had_dot && !had_exp && bytes.get(i) == Some(&b'n') {
                        i += 1;
                    }
                }
            }
            if saw_newline && (prev_was_class_modifier || pending_obj_modifier) {
                guard.top_expr_mut().pending_fn_async = false;
            }
            pending_switch_header = false;
            pending_switch_body = false;
            fn_params_pending = false;
            prev_was_async_decl = false;
            prev_was_async = false;
            pending_obj_modifier = false;
            after_export = false;
            after_export_default = false;
            prev_was_as = false;
            prev_was_class_modifier = false;
            guard.clear_transient_async_arrow();
            prev_pos = PrevPos::AfterExpr;
            prev_stmt_start_ident = false;
            saw_newline = false;
            continue;
        }

        // Identifiers and keywords (including `\uXXXX` and `\u{X...}` escapes).
        let ident_escape_start = if b == b'\\' {
            scan_ident_unicode_escape(bytes, i, true)
        } else {
            None
        };
        if b.is_ascii_alphabetic()
            || b == b'_'
            || b == b'$'
            || b >= 0x80
            || ident_escape_start.is_some()
        {
            let start = i;
            let starts_with_escape = ident_escape_start.is_some();
            let mut has_escape = starts_with_escape;
            let mut decoded: Option<String> = None;

            if let Some((_, next_pos)) = ident_escape_start {
                i = next_pos;
            } else if b < 0x80 {
                i += 1;
            } else if let Some(ch) = source[i..].chars().next() {
                i += ch.len_utf8();
            } else {
                i += 1;
            }

            while i < len {
                let c = bytes[i];
                if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' {
                    if let Some(ref mut buf) = decoded
                        && buf.len() < 32
                    {
                        buf.push(c as char);
                    }
                    i += 1;
                } else if c == b'\\'
                    && let Some((ch_opt, next_pos)) = scan_ident_unicode_escape(bytes, i, false)
                {
                    if !has_escape && !starts_with_escape && i - start <= 32 {
                        let mut buf = String::with_capacity(i - start + 8);
                        buf.push_str(&source[start..i]);
                        decoded = Some(buf);
                    }
                    has_escape = true;
                    if let Some(ref mut buf) = decoded
                        && buf.len() < 32
                    {
                        match ch_opt {
                            Some(ch) => buf.push(ch),
                            None => buf.push('\u{FFFD}'),
                        }
                    }
                    i = next_pos;
                } else if c >= 0x80 {
                    let Some(ch) = source[i..].chars().next() else {
                        i += 1;
                        continue;
                    };
                    if is_js_line_terminator(ch) || is_js_irregular_whitespace(ch) {
                        break;
                    }
                    if let Some(ref mut buf) = decoded
                        && buf.len() < 32
                    {
                        buf.push(ch);
                    }
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            // If the identifier started with `\`, SWC lexes it as `Token::Ident` (never a keyword).
            let raw_word = if starts_with_escape {
                Cow::Borrowed("")
            } else if let Some(buf) = decoded {
                Cow::Owned(buf)
            } else {
                Cow::Borrowed(&source[start..i])
            };
            let word = raw_word.as_ref();
            // Strict ECMAScript reserved words cannot contain Unicode escapes.
            let kw = if has_escape { "" } else { word };
            let is_prop_name = matches!(prev_pos, PrevPos::AfterDot | PrevPos::AfterOptionalChain);
            let in_obj_key_pos = guard.is_in_object()
                && (matches!(prev_pos, PrevPos::AfterComma | PrevPos::StmtStart)
                    || pending_obj_modifier);

            if !is_prop_name && in_obj_key_pos {
                if saw_newline && pending_obj_modifier {
                    guard.top_expr_mut().pending_fn_async = false;
                }
                if !guard.top_expr().saw_member_sep
                    && matches!(kw, "async" | "get" | "set")
                    && !matches!(
                        peek_next_non_ws_byte(i),
                        Some(b'(' | b':' | b'=' | b';' | b',' | b'}' | b'<' | b'?' | b'!')
                    )
                {
                    if kw == "async" {
                        guard.top_expr_mut().pending_fn_async = true;
                    }
                    pending_switch_header = false;
                    pending_switch_body = false;
                    fn_params_pending = false;
                    prev_was_async_decl = false;
                    prev_was_async = false;
                    pending_obj_modifier = true;
                    after_export = false;
                    after_export_default = false;
                    prev_was_as = false;
                    prev_was_class_modifier = false;
                    guard.clear_transient_async_arrow();
                    prev_pos = PrevPos::AfterBlockKeyword;
                    prev_stmt_start_ident = false;
                    saw_newline = false;
                    continue;
                }
            }

            if is_prop_name || in_obj_key_pos {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterExpr;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            let is_else = kw == "else";
            let is_while = kw == "while";
            guard.pop_done_if_not_else(is_else);
            guard.pop_do_wait_if_not_while(is_while);

            let is_stmt_keyword = !has_escape
                && (matches!(
                    kw,
                    "const"
                        | "let"
                        | "var"
                        | "function"
                        | "class"
                        | "export"
                        | "import"
                        | "enum"
                        | "return"
                        | "if"
                        | "for"
                        | "while"
                        | "do"
                        | "switch"
                        | "case"
                        | "try"
                        | "throw"
                        | "break"
                        | "continue"
                        | "debugger"
                ) || (is_ts && matches!(word, "interface" | "type" | "abstract" | "declare")));
            let continues_expr = matches!(kw, "in" | "instanceof" | "extends")
                || (is_ts && word == "implements" && guard.top_expr().pending_class_count > 0)
                || (is_ts
                    && !saw_newline
                    && matches!(word, "as" | "satisfies" | "is")
                    && matches!(
                        prev_pos,
                        PrevPos::AfterExpr
                            | PrevPos::AfterNormalParenClose
                            | PrevPos::AfterGt
                            | PrevPos::AfterOptionalChain
                    )
                    && !matches!(
                        peek_next_non_ws_byte(i),
                        Some(b'=' | b';' | b',' | b'.' | b':' | b'?' | b')' | b']')
                    ))
                || (kw == "of"
                    && matches!(
                        guard.current_delim_kind(),
                        Some(DelimKind::Paren {
                            header: Some(CtrlHeader::For),
                            for_semis: 0,
                            ..
                        })
                    )
                    && matches!(
                        prev_pos,
                        PrevPos::AfterExpr | PrevPos::AfterNormalParenClose
                    ));
            if !continues_expr && guard.can_asi(saw_newline, prev_pos, is_stmt_keyword, is_ts) {
                guard.reset_statement_chain();
                guard.finish_unbraced_stmts();
                guard.pop_done_if_not_else(is_else);
                guard.pop_do_wait_if_not_while(is_while);
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                prev_pos = PrevPos::StmtStart;
            }

            let in_class_body = matches!(
                guard.current_delim_kind(),
                Some(DelimKind::Brace {
                    role: BraceRole::Class { .. },
                })
            );
            if in_class_body && (prev_pos == PrevPos::StmtStart || prev_was_class_modifier) {
                if saw_newline && prev_was_class_modifier {
                    guard.top_expr_mut().pending_fn_async = false;
                }
                let is_async_modifier = kw == "async"
                    && !matches!(
                        peek_next_non_ws_byte(i),
                        Some(b'(' | b':' | b'=' | b';' | b',' | b'}' | b'<' | b'?' | b'!')
                    );
                let is_class_modifier_word = is_async_modifier
                    || matches!(
                        word,
                        "static"
                            | "get"
                            | "set"
                            | "accessor"
                            | "public"
                            | "private"
                            | "protected"
                            | "readonly"
                            | "override"
                            | "abstract"
                            | "declare"
                    );
                if is_async_modifier {
                    guard.top_expr_mut().pending_fn_async = true;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = is_class_modifier_word;
                guard.clear_transient_async_arrow();
                prev_pos = if is_async_modifier {
                    PrevPos::AfterBlockKeyword
                } else {
                    PrevPos::AfterExpr
                };
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }
            prev_was_class_modifier = false;
            pending_obj_modifier = false;

            if is_else && matches!(guard.stack.last(), Some(Frame::Stmt(StmtMode::IfDoneCons))) {
                if let Some(Frame::Stmt(top)) = guard.stack.last_mut() {
                    *top = StmtMode::IfElse;
                }
                pending_body = Some(CtrlBody::IfElse);
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterStmtKeyword;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if is_while
                && matches!(
                    guard.stack.last(),
                    Some(Frame::Stmt(StmtMode::DoAfterWhile))
                )
            {
                pending_header = None;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterCtrlHeader;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "if" {
                if pending_body == Some(CtrlBody::IfElse) {
                    pending_body = None;
                } else if let Some(body) = pending_body.take() {
                    let mode = match body {
                        CtrlBody::IfCons => StmtMode::IfCons,
                        CtrlBody::IfElse => StmtMode::IfElse,
                        CtrlBody::Single => StmtMode::SingleBody,
                        CtrlBody::Do => StmtMode::DoBody,
                    };
                    if !guard.push_frame(Frame::Stmt(mode)) {
                        return false;
                    }
                }
                pending_header = Some(CtrlHeader::If);
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterCtrlHeader;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "for" {
                if let Some(body) = pending_body.take() {
                    let mode = match body {
                        CtrlBody::IfCons => StmtMode::IfCons,
                        CtrlBody::IfElse => StmtMode::IfElse,
                        CtrlBody::Single => StmtMode::SingleBody,
                        CtrlBody::Do => StmtMode::DoBody,
                    };
                    if !guard.push_frame(Frame::Stmt(mode)) {
                        return false;
                    }
                }
                pending_header = Some(CtrlHeader::For);
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterCtrlHeader;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if matches!(kw, "while" | "with") {
                if let Some(body) = pending_body.take() {
                    let mode = match body {
                        CtrlBody::IfCons => StmtMode::IfCons,
                        CtrlBody::IfElse => StmtMode::IfElse,
                        CtrlBody::Single => StmtMode::SingleBody,
                        CtrlBody::Do => StmtMode::DoBody,
                    };
                    if !guard.push_frame(Frame::Stmt(mode)) {
                        return false;
                    }
                }
                pending_header = Some(CtrlHeader::Single);
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterCtrlHeader;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "do" {
                if let Some(body) = pending_body.take() {
                    let mode = match body {
                        CtrlBody::IfCons => StmtMode::IfCons,
                        CtrlBody::IfElse => StmtMode::IfElse,
                        CtrlBody::Single => StmtMode::SingleBody,
                        CtrlBody::Do => StmtMode::DoBody,
                    };
                    if !guard.push_frame(Frame::Stmt(mode)) {
                        return false;
                    }
                }
                pending_body = Some(CtrlBody::Do);
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterStmtKeyword;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "await" && pending_header == Some(CtrlHeader::For) {
                pending_switch_header = false;
                pending_switch_body = false;
                prev_was_async = false;
                saw_newline = false;
                continue;
            }

            if let Some(body) = pending_body.take() {
                let mode = match body {
                    CtrlBody::IfCons => StmtMode::IfCons,
                    CtrlBody::IfElse => StmtMode::IfElse,
                    CtrlBody::Single => StmtMode::SingleBody,
                    CtrlBody::Do => StmtMode::DoBody,
                };
                if !guard.push_frame(Frame::Stmt(mode)) {
                    return false;
                }
            }

            if matches!(kw, "in" | "instanceof" | "extends") {
                if !guard.bump_chain(false) {
                    return false;
                }
                if kw != "extends" {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.async_arrow_params_done = false;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if is_ts && word == "implements" && guard.top_expr().pending_class_count > 0 {
                if !guard.bump_chain(false) {
                    return false;
                }
                let expr = guard.top_expr_mut();
                expr.in_ts_type = true;
                expr.async_arrow_params_done = false;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterTsOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "of"
                && matches!(
                    guard.current_delim_kind(),
                    Some(DelimKind::Paren {
                        header: Some(CtrlHeader::For),
                        for_semis: 0,
                        ..
                    })
                )
                && matches!(
                    prev_pos,
                    PrevPos::AfterExpr | PrevPos::AfterNormalParenClose
                )
            {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if is_ts
                && !saw_newline
                && matches!(word, "as" | "satisfies")
                && matches!(
                    prev_pos,
                    PrevPos::AfterExpr
                        | PrevPos::AfterNormalParenClose
                        | PrevPos::AfterGt
                        | PrevPos::AfterOptionalChain
                )
            {
                if !guard.bump_chain(false) {
                    return false;
                }
                let expr = guard.top_expr_mut();
                expr.in_ts_type = true;
                expr.async_arrow_params_done = false;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = word == "as";
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterTsOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if is_ts
                && prev_pos != PrevPos::StmtStart
                && matches!(word, "keyof" | "unique" | "readonly" | "infer" | "asserts")
            {
                if !guard.bump_chain(false) {
                    return false;
                }
                guard.top_expr_mut().in_ts_type = true;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterTsOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if is_ts
                && !saw_newline
                && word == "is"
                && matches!(
                    prev_pos,
                    PrevPos::AfterExpr | PrevPos::AfterNormalParenClose | PrevPos::AfterGt
                )
            {
                if !guard.bump_chain(false) {
                    return false;
                }
                let expr = guard.top_expr_mut();
                expr.in_ts_type = true;
                expr.async_arrow_params_done = false;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterTsOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if is_ts && word == "out" && guard.top_expr().angle_depth > 0 {
                if !guard.bump_chain(false) {
                    return false;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterTsOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if is_ts
                && matches!(word, "abstract" | "declare" | "override")
                && !(matches!(
                    prev_pos,
                    PrevPos::StmtStart
                        | PrevPos::AfterStmtKeyword
                        | PrevPos::AfterBlockKeyword
                        | PrevPos::AfterCtrlParenClose
                ) && peek_next_non_ws_byte(i) == Some(b':'))
            {
                let is_decl_prefix = matches!(
                    prev_pos,
                    PrevPos::StmtStart
                        | PrevPos::AfterStmtKeyword
                        | PrevPos::AfterBlockKeyword
                        | PrevPos::AfterCtrlParenClose
                ) || after_export;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = if is_decl_prefix {
                    PrevPos::AfterBlockKeyword
                } else {
                    PrevPos::AfterExpr
                };
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "void"
                && is_ts
                && (guard.top_expr().in_ts_type
                    || (!guard.is_in_object()
                        && (prev_pos == PrevPos::AfterColon
                            || (prev_pos == PrevPos::AfterArrow
                                && (guard.top_expr().pending_fn_decl
                                    || guard.top_expr().pending_fn_expr)))))
            {
                // TypeScript `: void`, `as void`, `satisfies void`, union `| void`, or
                // `() => void` type annotation (including inside object values), not unary `void`.
                pending_switch_header = false;
                pending_switch_body = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterExpr;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if matches!(kw, "await" | "yield")
                && ((kw == "await" && !is_module && !guard.in_async_scope())
                    || (kw == "yield" && !guard.in_generator_scope()))
                && matches!(
                    prev_pos,
                    PrevPos::StmtStart
                        | PrevPos::AfterStmtKeyword
                        | PrevPos::AfterBlockKeyword
                        | PrevPos::AfterCtrlParenClose
                )
                && peek_next_non_ws_byte(i) == Some(b':')
            {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_stmt_start_ident = true;
                prev_pos = PrevPos::AfterExpr;
                saw_newline = false;
                continue;
            }

            if matches!(kw, "typeof" | "void" | "delete" | "new" | "await" | "yield") {
                if !guard.bump_chain(false) {
                    return false;
                }
                if kw != "typeof" {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = if kw == "yield" {
                    if guard.in_generator_scope() {
                        PrevPos::AfterYield
                    } else {
                        PrevPos::AfterExpr
                    }
                } else if kw == "await" {
                    if is_module || guard.in_async_scope() {
                        PrevPos::AfterOp
                    } else {
                        PrevPos::AfterExpr
                    }
                } else {
                    PrevPos::AfterOp
                };
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "case" {
                let expr = guard.top_expr_mut();
                expr.pending_case = true;
                expr.in_ts_type = false;
                expr.ts_ternary_depth = 0;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "default" {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                prev_was_as = false;
                {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                }
                guard.clear_transient_async_arrow();
                if after_export {
                    after_export = false;
                    after_export_default = true;
                    prev_pos = PrevPos::AfterOp;
                } else {
                    after_export_default = false;
                    if !guard.is_in_object() {
                        guard.top_expr_mut().pending_case = true;
                    }
                    prev_pos = PrevPos::AfterBlockKeyword;
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "import" {
                if !guard.bump_chain(false) {
                    return false;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if matches!(kw, "return" | "throw" | "else" | "export") {
                {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = kw == "export";
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = if kw == "return" {
                    PrevPos::AfterReturn
                } else if kw == "else" {
                    PrevPos::AfterStmtKeyword
                } else {
                    PrevPos::AfterOp
                };
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "function" {
                let is_async = prev_was_async && !saw_newline;
                guard.top_expr_mut().in_ts_type = false;
                guard.top_expr_mut().ts_ternary_depth = 0;
                let in_stmt_container = matches!(
                    guard.current_delim_kind(),
                    None | Some(DelimKind::Brace {
                        role: BraceRole::Block { .. }
                            | BraceRole::FnBody { .. }
                            | BraceRole::ArrowBody { .. },
                    }) | Some(DelimKind::TemplateBrace)
                );
                let is_decl = in_stmt_container
                    && (matches!(
                        prev_pos,
                        PrevPos::StmtStart
                            | PrevPos::AfterStmtKeyword
                            | PrevPos::AfterBlockKeyword
                            | PrevPos::AfterCtrlParenClose
                    ) || prev_was_async_decl
                        || after_export
                        || after_export_default);
                let expr = guard.top_expr_mut();
                expr.pending_fn_decl = is_decl;
                expr.pending_fn_expr = !is_decl;
                expr.pending_fn_async = is_async;
                expr.pending_fn_gen = false;
                expr.async_arrow_params_done = false;
                expr.async_arrow_ident_done = false;
                expr.pending_async_after_generics = false;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = true;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_pos = PrevPos::AfterBlockKeyword;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if kw == "class" {
                {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.pending_fn_decl = false;
                    expr.pending_fn_expr = false;
                    expr.pending_fn_async = false;
                    expr.pending_fn_gen = false;
                }
                if !guard.bump_chain(false) {
                    return false;
                }
                let in_stmt_container = matches!(
                    guard.current_delim_kind(),
                    None | Some(DelimKind::Brace {
                        role: BraceRole::Block { .. }
                            | BraceRole::FnBody { .. }
                            | BraceRole::ArrowBody { .. },
                    }) | Some(DelimKind::TemplateBrace)
                );
                let is_decl = in_stmt_container
                    && (matches!(
                        prev_pos,
                        PrevPos::StmtStart
                            | PrevPos::AfterStmtKeyword
                            | PrevPos::AfterBlockKeyword
                            | PrevPos::AfterCtrlParenClose
                    ) || after_export
                        || after_export_default);
                let expr = guard.top_expr_mut();
                if expr.pending_class_count == 0 {
                    expr.outermost_class_is_decl = is_decl;
                }
                expr.pending_class_count += 1;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterBlockKeyword;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if matches!(kw, "try" | "catch" | "finally" | "switch") {
                {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                }
                pending_switch_header = kw == "switch";
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterBlockKeyword;
                prev_stmt_start_ident = false;
                saw_newline = false;
                continue;
            }

            if matches!(kw, "const" | "var" | "break" | "continue" | "debugger") || word == "let" {
                let was_as_const = kw == "const" && prev_was_as;
                let was_async_let = word == "let" && prev_was_async && !saw_newline;
                if !was_as_const {
                    guard.top_expr_mut().in_ts_type = false;
                    guard.top_expr_mut().ts_ternary_depth = 0;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                if was_async_let {
                    guard.top_expr_mut().async_arrow_ident_done = true;
                    prev_pos = PrevPos::AfterExpr;
                    prev_stmt_start_ident = false;
                } else if word == "let"
                    && matches!(
                        prev_pos,
                        PrevPos::StmtStart
                            | PrevPos::AfterStmtKeyword
                            | PrevPos::AfterBlockKeyword
                            | PrevPos::AfterCtrlParenClose
                    )
                    && peek_next_non_ws_byte(i) == Some(b':')
                {
                    prev_pos = PrevPos::AfterExpr;
                    prev_stmt_start_ident = true;
                } else if kw == "debugger" {
                    guard.reset_statement_chain();
                    guard.finish_unbraced_stmts();
                    prev_pos = PrevPos::StmtStart;
                    prev_stmt_start_ident = false;
                } else {
                    prev_pos = if was_as_const {
                        PrevPos::AfterExpr
                    } else if matches!(kw, "break" | "continue") {
                        PrevPos::AfterBreak
                    } else {
                        PrevPos::AfterDeclKeyword
                    };
                    prev_stmt_start_ident = false;
                }
                saw_newline = false;
                continue;
            }

            if kw == "async"
                && !matches!(
                    prev_pos,
                    PrevPos::AfterExpr
                        | PrevPos::AfterNormalParenClose
                        | PrevPos::AfterGt
                        | PrevPos::AfterIncDec
                        | PrevPos::AfterDeclKeyword
                        | PrevPos::AfterTsOp
                        | PrevPos::AfterDot
                        | PrevPos::AfterOptionalChain
                )
            {
                prev_was_async_decl = matches!(
                    prev_pos,
                    PrevPos::StmtStart
                        | PrevPos::AfterStmtKeyword
                        | PrevPos::AfterBlockKeyword
                        | PrevPos::AfterCtrlParenClose
                ) || after_export
                    || after_export_default;
                prev_was_async = true;
                pending_switch_header = false;
                pending_switch_body = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_stmt_start_ident = matches!(
                    prev_pos,
                    PrevPos::StmtStart
                        | PrevPos::AfterStmtKeyword
                        | PrevPos::AfterBlockKeyword
                        | PrevPos::AfterCtrlParenClose
                );
                prev_pos = PrevPos::AfterExpr;
                saw_newline = false;
                continue;
            }

            if fn_params_pending {
                // Function name right after `function` keeps `fn_params_pending`.
                pending_switch_header = false;
                pending_switch_body = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                guard.clear_transient_async_arrow();
                prev_stmt_start_ident = false;
                prev_pos = PrevPos::AfterExpr;
                saw_newline = false;
                continue;
            }

            let is_async_arrow_ident = prev_was_async && !saw_newline;
            pending_switch_header = false;
            pending_switch_body = false;
            prev_was_async_decl = false;
            prev_was_async = false;
            after_export = false;
            after_export_default = false;
            prev_was_as = false;
            guard.clear_transient_async_arrow();
            guard.top_expr_mut().async_arrow_ident_done = is_async_arrow_ident;
            prev_stmt_start_ident = matches!(
                prev_pos,
                PrevPos::StmtStart
                    | PrevPos::AfterStmtKeyword
                    | PrevPos::AfterBlockKeyword
                    | PrevPos::AfterCtrlParenClose
            );
            prev_pos = PrevPos::AfterExpr;
            saw_newline = false;
            continue;
        }

        // Punctuators and operators.
        match b {
            b'(' => {
                let is_do_while_cond = matches!(
                    guard.stack.last(),
                    Some(Frame::Stmt(StmtMode::DoAfterWhile))
                );
                let is_switch_cond = pending_switch_header;
                pending_switch_header = false;
                pending_switch_body = false;
                let header = if is_do_while_cond || is_switch_cond {
                    None
                } else {
                    pending_header.take()
                };
                let is_fn_params = fn_params_pending;
                let is_async_arrow_candidate = !is_do_while_cond
                    && !is_switch_cond
                    && header.is_none()
                    && (prev_was_async || guard.top_expr().pending_async_after_generics)
                    && !saw_newline;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();

                let is_method_params = !is_do_while_cond
                    && !is_switch_cond
                    && header.is_none()
                    && !is_fn_params
                    && !guard.top_expr().saw_member_sep
                    && matches!(
                        guard.current_delim_kind(),
                        Some(DelimKind::Brace {
                            role: BraceRole::Class { .. } | BraceRole::Object,
                        })
                    )
                    && matches!(prev_pos, PrevPos::AfterExpr | PrevPos::AfterGt);

                let mut was_postfix = false;
                if header.is_none() && !is_do_while_cond && !is_switch_cond {
                    was_postfix = !is_fn_params
                        && !is_method_params
                        && matches!(
                            prev_pos,
                            PrevPos::AfterExpr
                                | PrevPos::AfterNormalParenClose
                                | PrevPos::AfterOptionalChain
                                | PrevPos::AfterGt
                        );
                    if was_postfix && !guard.bump_chain(false) {
                        return false;
                    }
                    if !take_pending_body(&mut guard, &mut pending_body) {
                        return false;
                    }
                }
                if !guard.push_frame(Frame::Delim {
                    kind: DelimKind::Paren {
                        header,
                        for_semis: 0,
                        is_do_while_cond,
                        is_switch_cond,
                        was_postfix,
                        is_async_arrow_candidate,
                        is_method_params,
                    },
                    expr: ExprState::default(),
                }) {
                    return false;
                }
                prev_pos = PrevPos::AfterOpenDelim;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b'[' => {
                if saw_newline && (prev_was_class_modifier || pending_obj_modifier) {
                    guard.top_expr_mut().pending_fn_async = false;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                let was_postfix = matches!(
                    prev_pos,
                    PrevPos::AfterExpr
                        | PrevPos::AfterNormalParenClose
                        | PrevPos::AfterOptionalChain
                        | PrevPos::AfterGt
                );
                if was_postfix && !guard.bump_chain(false) {
                    return false;
                }
                if !take_pending_body(&mut guard, &mut pending_body) {
                    return false;
                }
                if !guard.push_frame(Frame::Delim {
                    kind: DelimKind::Bracket { was_postfix },
                    expr: ExprState::default(),
                }) {
                    return false;
                }
                prev_pos = PrevPos::AfterOpenDelim;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b'{' => {
                let is_switch = pending_switch_body;
                pending_header = None;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                let exported_brace = after_export;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                let ctrl_body = pending_body.take().map(|body| match body {
                    CtrlBody::IfCons => StmtMode::IfCons,
                    CtrlBody::IfElse => StmtMode::IfElse,
                    CtrlBody::Single => StmtMode::SingleBody,
                    CtrlBody::Do => StmtMode::DoBody,
                });
                if ctrl_body.is_none() {
                    guard.pop_done_if_not_else(false);
                    guard.pop_do_wait_if_not_while(false);
                }
                let role = if let Some(body) = ctrl_body {
                    BraceRole::Block {
                        ctrl_body: Some(body),
                        is_switch: false,
                    }
                } else if is_switch {
                    BraceRole::Block {
                        ctrl_body: None,
                        is_switch: true,
                    }
                } else if guard.top_expr().pending_class_count > 0 {
                    let expr = guard.top_expr_mut();
                    expr.pending_class_count -= 1;
                    let is_expr = if expr.pending_class_count == 0 {
                        let is_decl = expr.outermost_class_is_decl;
                        expr.outermost_class_is_decl = false;
                        !is_decl
                    } else {
                        true
                    };
                    BraceRole::Class { is_expr }
                } else {
                    let is_object =
                        matches!(
                            prev_pos,
                            PrevPos::AfterOp
                                | PrevPos::AfterOpenDelim
                                | PrevPos::AfterComma
                                | PrevPos::AfterColon
                                | PrevPos::AfterQuestion
                                | PrevPos::AfterTsOp
                                | PrevPos::AfterDeclKeyword
                        ) || (matches!(prev_pos, PrevPos::AfterReturn | PrevPos::AfterYield)
                            && !saw_newline)
                            || (is_ts
                                && guard.top_expr().in_ts_type
                                && prev_pos == PrevPos::AfterArrow)
                            || exported_brace;
                    if is_object {
                        BraceRole::Object
                    } else if prev_pos == PrevPos::AfterArrow {
                        let frame_idx = guard.top_expr_idx();
                        let is_async = if guard
                            .concise_arrows
                            .last()
                            .is_some_and(|e| e.0 == frame_idx)
                        {
                            guard.concise_arrows.pop().is_some_and(|e| e.2)
                        } else {
                            false
                        };
                        BraceRole::ArrowBody { is_async }
                    } else if guard.top_expr().pending_fn_decl || guard.top_expr().pending_fn_expr {
                        let expr = guard.top_expr_mut();
                        let is_expr = expr.pending_fn_expr;
                        let is_async = expr.pending_fn_async;
                        let is_gen = expr.pending_fn_gen;
                        expr.pending_fn_decl = false;
                        expr.pending_fn_expr = false;
                        expr.pending_fn_async = false;
                        expr.pending_fn_gen = false;
                        BraceRole::FnBody {
                            is_expr,
                            is_async,
                            is_gen,
                        }
                    } else {
                        BraceRole::Block {
                            ctrl_body: None,
                            is_switch: false,
                        }
                    }
                };
                if !guard.push_frame(Frame::Delim {
                    kind: DelimKind::Brace { role },
                    expr: ExprState::default(),
                }) {
                    return false;
                }
                prev_pos = PrevPos::StmtStart;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b')' => {
                pending_header = None;
                pending_body = None;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                while matches!(guard.stack.last(), Some(Frame::Stmt(_))) {
                    guard.pop_frame();
                }
                let Some(Frame::Delim {
                    kind:
                        DelimKind::Paren {
                            header,
                            for_semis: _,
                            is_do_while_cond,
                            is_switch_cond,
                            was_postfix,
                            is_async_arrow_candidate,
                            is_method_params,
                        },
                    expr,
                }) = guard.pop_frame()
                else {
                    return false;
                };
                if is_do_while_cond {
                    if matches!(
                        guard.stack.last(),
                        Some(Frame::Stmt(StmtMode::DoAfterWhile))
                    ) {
                        guard.pop_frame();
                        guard.finish_unbraced_stmts();
                    }
                    guard.reset_statement_chain();
                    prev_pos = PrevPos::StmtStart;
                } else if is_switch_cond {
                    let child_depth = expr.chain_ops.max(expr.max_sibling_depth);
                    if !guard.inherit_child_depth(1 + child_depth) {
                        return false;
                    }
                    pending_switch_body = true;
                    prev_pos = PrevPos::AfterNormalParenClose;
                } else if let Some(h) = header {
                    pending_body = Some(match h {
                        CtrlHeader::If => CtrlBody::IfCons,
                        CtrlHeader::Single | CtrlHeader::For => CtrlBody::Single,
                    });
                    prev_pos = PrevPos::AfterCtrlParenClose;
                } else {
                    let child_depth = expr.chain_ops.max(expr.max_sibling_depth);
                    let add = if was_postfix || is_method_params {
                        child_depth
                    } else {
                        1 + child_depth
                    };
                    if !guard.inherit_child_depth(add) {
                        return false;
                    }
                    if is_async_arrow_candidate {
                        guard.top_expr_mut().async_arrow_params_done = true;
                    }
                    if is_method_params {
                        if matches!(
                            guard.current_delim_kind(),
                            Some(DelimKind::Brace {
                                role: BraceRole::Class { .. },
                            })
                        ) {
                            let outer = guard.top_expr_mut();
                            outer.pending_fn_decl = true;
                            outer.pending_fn_expr = false;
                        } else if guard.is_in_object() {
                            let outer = guard.top_expr_mut();
                            outer.pending_fn_decl = false;
                            outer.pending_fn_expr = true;
                        }
                    }
                    prev_pos = PrevPos::AfterNormalParenClose;
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b']' => {
                pending_header = None;
                pending_body = None;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                while matches!(guard.stack.last(), Some(Frame::Stmt(_))) {
                    guard.pop_frame();
                }
                let Some(Frame::Delim {
                    kind: DelimKind::Bracket { was_postfix },
                    expr,
                }) = guard.pop_frame()
                else {
                    return false;
                };
                let child_depth = expr.chain_ops.max(expr.max_sibling_depth);
                let add = if was_postfix {
                    child_depth
                } else {
                    1 + child_depth
                };
                if !guard.inherit_child_depth(add) {
                    return false;
                }
                guard.clear_transient_async_arrow();
                prev_pos = PrevPos::AfterExpr;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b'}' => {
                pending_header = None;
                pending_body = None;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                while matches!(guard.stack.last(), Some(Frame::Stmt(_))) {
                    guard.pop_frame();
                }
                match guard.pop_frame() {
                    Some(Frame::Delim {
                        kind: DelimKind::Brace { role },
                        expr,
                    }) => match role {
                        BraceRole::Object => {
                            let child_depth = expr.chain_ops.max(expr.max_sibling_depth);
                            if !guard.inherit_child_depth(1 + child_depth) {
                                return false;
                            }
                            prev_pos = PrevPos::AfterExpr;
                        }
                        BraceRole::ArrowBody { .. } => {
                            let child_depth = expr.chain_ops.max(expr.max_sibling_depth);
                            if !guard.inherit_child_depth(1 + child_depth) {
                                return false;
                            }
                            prev_pos = PrevPos::AfterArrowBody;
                        }
                        BraceRole::FnBody { is_expr, .. } | BraceRole::Class { is_expr } => {
                            if is_expr {
                                let child_depth = expr.chain_ops.max(expr.max_sibling_depth);
                                if !guard.inherit_child_depth(1 + child_depth) {
                                    return false;
                                }
                                prev_pos = PrevPos::AfterExpr;
                            } else {
                                guard.reset_statement_chain();
                                guard.finish_unbraced_stmts();
                                prev_pos = PrevPos::StmtStart;
                            }
                        }
                        BraceRole::Block { ctrl_body, .. } => {
                            match ctrl_body {
                                Some(StmtMode::IfCons) => {
                                    if !guard.push_frame(Frame::Stmt(StmtMode::IfDoneCons)) {
                                        return false;
                                    }
                                }
                                Some(StmtMode::DoBody) => {
                                    if !guard.push_frame(Frame::Stmt(StmtMode::DoAfterWhile)) {
                                        return false;
                                    }
                                }
                                Some(StmtMode::IfElse | StmtMode::SingleBody) => {
                                    guard.finish_unbraced_stmts();
                                }
                                Some(StmtMode::IfDoneCons | StmtMode::DoAfterWhile) | None => {
                                    guard.finish_unbraced_stmts();
                                }
                            }
                            if guard.top_expr().ternary_depth == 0 {
                                guard.reset_statement_chain();
                            }
                            prev_pos = PrevPos::StmtStart;
                        }
                    },
                    Some(Frame::Delim {
                        kind: DelimKind::TemplateBrace,
                        expr,
                    }) => {
                        let brace_depth = expr.chain_ops.max(expr.max_sibling_depth);
                        let Some(Frame::TemplateLit { max_expr_depth, .. }) =
                            guard.stack.last_mut()
                        else {
                            return false;
                        };
                        *max_expr_depth = (*max_expr_depth).max(1 + brace_depth);
                        prev_pos = PrevPos::AfterOpenDelim;
                    }
                    _ => return false,
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b';' => {
                pending_header = None;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                if let Some(body) = pending_body.take() {
                    let mode = match body {
                        CtrlBody::IfCons => StmtMode::IfCons,
                        CtrlBody::IfElse => StmtMode::IfElse,
                        CtrlBody::Single => StmtMode::SingleBody,
                        CtrlBody::Do => StmtMode::DoBody,
                    };
                    if !guard.push_frame(Frame::Stmt(mode)) {
                        return false;
                    }
                }
                for frame in guard.stack.iter_mut().rev() {
                    match frame {
                        Frame::Delim {
                            kind:
                                DelimKind::Paren {
                                    header: Some(CtrlHeader::For),
                                    for_semis,
                                    ..
                                },
                            ..
                        } => {
                            *for_semis = for_semis.saturating_add(1);
                            break;
                        }
                        Frame::Delim { .. } | Frame::Root(_) => break,
                        Frame::Stmt(_) | Frame::TemplateLit { .. } => {}
                    }
                }
                guard.reset_statement_chain();
                if matches!(
                    guard.current_delim_kind(),
                    None | Some(DelimKind::Brace {
                        role: BraceRole::Block { .. }
                            | BraceRole::FnBody { .. }
                            | BraceRole::Class { .. }
                            | BraceRole::ArrowBody { .. },
                    }) | Some(DelimKind::TemplateBrace)
                ) {
                    guard.finish_unbraced_stmts();
                }
                prev_pos = PrevPos::StmtStart;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b',' => {
                pending_header = None;
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                if !take_pending_body(&mut guard, &mut pending_body) {
                    return false;
                }
                guard.reset_comma_chain();
                prev_pos = PrevPos::AfterComma;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b'?' => {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                if !take_pending_body(&mut guard, &mut pending_body) {
                    return false;
                }
                if bytes.get(i + 1) == Some(&b'.')
                    && !bytes.get(i + 2).is_some_and(u8::is_ascii_digit)
                {
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    guard.clear_transient_async_arrow();
                    prev_pos = PrevPos::AfterOptionalChain;
                    i += 2;
                } else if bytes.get(i + 1) == Some(&b'?') {
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    guard.clear_transient_async_arrow();
                    prev_pos = PrevPos::AfterOp;
                    i += if bytes.get(i + 2) == Some(&b'=') {
                        3
                    } else {
                        2
                    };
                } else {
                    if is_ts && guard.top_expr().in_ts_type {
                        guard.top_expr_mut().ts_ternary_depth += 1;
                    }
                    if !guard.bump_chain(true) {
                        return false;
                    }
                    guard.clear_transient_async_arrow();
                    prev_pos = PrevPos::AfterQuestion;
                    i += 1;
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b':' => {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                if prev_pos == PrevPos::AfterQuestion {
                    // TypeScript optional property/param `name?: Type`: undo the `?` ternary bump,
                    // while charging the chain (never reset on `:`).
                    let expr = guard.top_expr_mut();
                    expr.ternary_depth = expr.ternary_depth.saturating_sub(1);
                    expr.saw_member_sep = true;
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    if is_ts && !guard.is_in_object() {
                        guard.top_expr_mut().in_ts_type = true;
                    }
                    guard.clear_transient_async_arrow();
                    prev_pos = PrevPos::AfterColon;
                } else if guard.top_expr().ternary_depth > 0 {
                    let frame_idx = guard.top_expr_idx();
                    let new_td = {
                        let expr = guard.top_expr_mut();
                        expr.ternary_depth -= 1;
                        if expr.ts_ternary_depth > 0 {
                            expr.ts_ternary_depth -= 1;
                        } else {
                            expr.in_ts_type = false;
                            expr.async_arrow_params_done = false;
                        }
                        expr.ternary_depth
                    };
                    while guard
                        .concise_arrows
                        .last()
                        .is_some_and(|e| e.0 == frame_idx && e.1 > new_td)
                    {
                        guard.concise_arrows.pop();
                    }
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    guard.clear_transient_async_arrow();
                    prev_pos = PrevPos::AfterOp;
                } else if guard.in_switch_body() && guard.top_expr().pending_case {
                    guard.reset_statement_chain();
                    guard.finish_unbraced_stmts();
                    prev_pos = PrevPos::StmtStart;
                } else if !guard.is_in_object() && guard.top_expr().pending_case {
                    let expr = guard.top_expr_mut();
                    expr.pending_case = false;
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    guard.clear_transient_async_arrow();
                    prev_pos = PrevPos::StmtStart;
                } else if (prev_stmt_start_ident || prev_pos == PrevPos::AfterYield)
                    && !guard.is_in_object()
                    && !matches!(
                        guard.current_delim_kind(),
                        Some(
                            DelimKind::Brace {
                                role: BraceRole::Class { .. },
                            } | DelimKind::Paren { .. }
                                | DelimKind::Bracket { .. }
                        )
                    )
                {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    guard.clear_transient_async_arrow();
                    pending_body = Some(CtrlBody::Single);
                    prev_pos = PrevPos::StmtStart;
                } else {
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    let in_obj = guard.is_in_object();
                    let keep_async_return_type = is_ts
                        && !in_obj
                        && prev_pos == PrevPos::AfterNormalParenClose
                        && guard.top_expr().async_arrow_params_done;
                    {
                        let expr = guard.top_expr_mut();
                        expr.saw_member_sep = true;
                        if is_ts && !in_obj {
                            expr.in_ts_type = true;
                        }
                        if !keep_async_return_type {
                            expr.async_arrow_params_done = false;
                        }
                    }
                    guard.clear_transient_async_arrow();
                    prev_pos = PrevPos::AfterColon;
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            b'.' => {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                if bytes.get(i + 1) == Some(&b'.') && bytes.get(i + 2) == Some(&b'.') {
                    if !take_pending_body(&mut guard, &mut pending_body) {
                        return false;
                    }
                    prev_pos = PrevPos::AfterOp;
                    i += 3;
                } else {
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    prev_pos = PrevPos::AfterDot;
                    i += 1;
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b'=' => {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                if bytes.get(i + 1) == Some(&b'>') {
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    let frame_idx = guard.top_expr_idx();
                    let push_concise = {
                        let expr = guard.top_expr_mut();
                        let is_ts_fn_type_arrow = is_ts
                            && (expr.in_ts_type || expr.angle_depth > 0)
                            && prev_pos == PrevPos::AfterNormalParenClose
                            && !expr.async_arrow_params_done;
                        if is_ts_fn_type_arrow {
                            expr.async_arrow_ident_done = false;
                            expr.pending_async_after_generics = false;
                            None
                        } else {
                            let is_async_arrow = !saw_newline
                                && (expr.async_arrow_params_done || expr.async_arrow_ident_done);
                            expr.in_ts_type = false;
                            expr.ts_ternary_depth = 0;
                            expr.async_arrow_params_done = false;
                            expr.async_arrow_ident_done = false;
                            expr.pending_async_after_generics = false;
                            Some((frame_idx, expr.ternary_depth, is_async_arrow))
                        }
                    };
                    if let Some(entry) = push_concise {
                        guard.concise_arrows.push(entry);
                    }
                    prev_pos = PrevPos::AfterArrow;
                    i += 2;
                } else {
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    {
                        let expr = guard.top_expr_mut();
                        expr.in_ts_type = false;
                        expr.ts_ternary_depth = 0;
                        expr.saw_member_sep = true;
                        expr.pending_fn_decl = false;
                        expr.pending_fn_expr = false;
                        expr.pending_fn_async = false;
                        expr.pending_fn_gen = false;
                        expr.async_arrow_params_done = false;
                        expr.async_arrow_ident_done = false;
                        expr.pending_async_after_generics = false;
                        if bytes.get(i + 1) == Some(&b'=') {
                            expr.angle_depth = 0;
                            expr.pending_async_generics = false;
                        }
                    }
                    prev_pos = PrevPos::AfterOp;
                    i += if bytes.get(i + 1) == Some(&b'=') {
                        if bytes.get(i + 2) == Some(&b'=') {
                            3
                        } else {
                            2
                        }
                    } else {
                        1
                    };
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b'+' | b'-' => {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                let is_single_sign =
                    bytes.get(i + 1) != Some(&b) && bytes.get(i + 1) != Some(&b'=');
                let keep_ts_type = is_ts
                    && is_single_sign
                    && guard.top_expr().in_ts_type
                    && matches!(
                        prev_pos,
                        PrevPos::AfterTsOp
                            | PrevPos::AfterOp
                            | PrevPos::AfterOpenDelim
                            | PrevPos::AfterComma
                            | PrevPos::AfterQuestion
                            | PrevPos::AfterColon
                            | PrevPos::AfterArrow
                    );
                {
                    let expr = guard.top_expr_mut();
                    if !keep_ts_type {
                        expr.in_ts_type = false;
                        expr.ts_ternary_depth = 0;
                    }
                    expr.async_arrow_params_done = false;
                    expr.async_arrow_ident_done = false;
                    expr.pending_async_after_generics = false;
                }
                if bytes.get(i + 1) == Some(&b) {
                    if pending_body.is_none() && guard.can_asi(saw_newline, prev_pos, false, is_ts)
                    {
                        guard.reset_statement_chain();
                        guard.finish_unbraced_stmts();
                        prev_pos = PrevPos::StmtStart;
                    }
                    let is_postfix = !saw_newline
                        && matches!(
                            prev_pos,
                            PrevPos::AfterExpr | PrevPos::AfterNormalParenClose
                        );
                    if !is_postfix && !take_pending_body(&mut guard, &mut pending_body) {
                        return false;
                    }
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    prev_pos = if is_postfix {
                        PrevPos::AfterExpr
                    } else {
                        PrevPos::AfterIncDec
                    };
                    i += 2;
                } else {
                    if matches!(prev_pos, PrevPos::StmtStart | PrevPos::AfterOp)
                        && !take_pending_body(&mut guard, &mut pending_body)
                    {
                        return false;
                    }
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    prev_pos = PrevPos::AfterOp;
                    i += if bytes.get(i + 1) == Some(&b'=') {
                        2
                    } else {
                        1
                    };
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b'!' | b'~' => {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                if b == b'!' && bytes.get(i + 1) == Some(&b'=') {
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    prev_pos = PrevPos::AfterOp;
                    i += if bytes.get(i + 2) == Some(&b'=') {
                        3
                    } else {
                        2
                    };
                } else if b == b'!'
                    && is_ts
                    && !saw_newline
                    && matches!(
                        prev_pos,
                        PrevPos::AfterExpr | PrevPos::AfterNormalParenClose
                    )
                {
                    // TypeScript postfix non-null assertion (`expr!`).
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    prev_pos = PrevPos::AfterExpr;
                    i += 1;
                } else {
                    if pending_body.is_none() && guard.can_asi(saw_newline, prev_pos, false, is_ts)
                    {
                        guard.reset_statement_chain();
                        guard.finish_unbraced_stmts();
                        guard.pop_done_if_not_else(false);
                        guard.pop_do_wait_if_not_while(false);
                    }
                    if !take_pending_body(&mut guard, &mut pending_body) {
                        return false;
                    }
                    if !guard.bump_chain(false) {
                        return false;
                    }
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.async_arrow_params_done = false;
                    prev_pos = PrevPos::AfterOp;
                    i += 1;
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b'*' | b'/' | b'%' | b'^' => {
                pending_switch_header = false;
                pending_switch_body = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                let in_class_body = matches!(
                    guard.current_delim_kind(),
                    Some(DelimKind::Brace {
                        role: BraceRole::Class { .. },
                    })
                );
                let is_plain_star =
                    b == b'*' && bytes.get(i + 1) != Some(&b'*') && bytes.get(i + 1) != Some(&b'=');
                let is_fn_gen_star = is_plain_star && fn_params_pending;
                let is_method_gen_star = is_plain_star
                    && !guard.top_expr().saw_member_sep
                    && ((guard.is_in_object()
                        && (matches!(prev_pos, PrevPos::StmtStart | PrevPos::AfterComma)
                            || pending_obj_modifier))
                        || (in_class_body
                            && (prev_pos == PrevPos::StmtStart || prev_was_class_modifier)));
                if is_fn_gen_star || is_method_gen_star {
                    if saw_newline && (prev_was_class_modifier || pending_obj_modifier) {
                        guard.top_expr_mut().pending_fn_async = false;
                    }
                    let expr = guard.top_expr_mut();
                    expr.pending_fn_gen = true;
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    guard.clear_transient_async_arrow();
                    if is_method_gen_star {
                        fn_params_pending = false;
                        if in_class_body {
                            prev_was_class_modifier = true;
                        }
                        if guard.is_in_object() {
                            pending_obj_modifier = true;
                        }
                    }
                    prev_pos = PrevPos::AfterBlockKeyword;
                    prev_stmt_start_ident = false;
                    saw_newline = false;
                    i += 1;
                    continue;
                }
                fn_params_pending = false;
                pending_obj_modifier = false;
                prev_was_class_modifier = false;
                {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.async_arrow_params_done = false;
                    expr.async_arrow_ident_done = false;
                    expr.pending_async_after_generics = false;
                }
                if !guard.bump_chain(false) {
                    return false;
                }
                prev_pos = PrevPos::AfterOp;
                if b == b'*' && bytes.get(i + 1) == Some(&b'*') {
                    i += if bytes.get(i + 2) == Some(&b'=') {
                        3
                    } else {
                        2
                    };
                } else {
                    i += if bytes.get(i + 1) == Some(&b'=') {
                        2
                    } else {
                        1
                    };
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b'<' => {
                let starts_async_generics = is_ts
                    && prev_was_async
                    && !saw_newline
                    && bytes.get(i + 1) != Some(&b'<')
                    && bytes.get(i + 1) != Some(&b'=');
                pending_switch_header = false;
                pending_switch_body = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                if !guard.bump_chain(false) {
                    return false;
                }
                if bytes.get(i + 1) == Some(&b'<') {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    fn_params_pending = false;
                    i += if bytes.get(i + 2) == Some(&b'=') {
                        3
                    } else {
                        2
                    };
                } else if bytes.get(i + 1) == Some(&b'=') {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    fn_params_pending = false;
                    i += 2;
                } else {
                    let generic_context = {
                        let expr = guard.top_expr();
                        expr.in_ts_type
                            || expr.angle_depth > 0
                            || expr.pending_fn_decl
                            || expr.pending_fn_expr
                            || expr.pending_class_count > 0
                            || expr.pending_async_generics
                    };
                    let looks_generic = if !is_ts {
                        false
                    } else if generic_context {
                        true
                    } else if let Some(&cached) = ts_generic_cache.get(&i) {
                        cached
                    } else {
                        match looks_like_ts_type_args(bytes, i + 1, &mut ts_generic_cache) {
                            Ok(value) => value,
                            Err(()) => return false,
                        }
                    };
                    let expr = guard.top_expr_mut();
                    if looks_generic {
                        expr.angle_depth += 1;
                    }
                    if starts_async_generics {
                        expr.pending_async_generics = true;
                    }
                    i += 1;
                }
                prev_pos = PrevPos::AfterOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b'>' => {
                pending_switch_header = false;
                pending_switch_body = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                if !guard.bump_chain(false) {
                    return false;
                }
                if bytes.get(i + 1) == Some(&b'=') {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    fn_params_pending = false;
                    prev_pos = PrevPos::AfterOp;
                    i += 2;
                } else if bytes.get(i + 1) == Some(&b'>') && bytes.get(i + 2) == Some(&b'=') {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    fn_params_pending = false;
                    prev_pos = PrevPos::AfterOp;
                    i += 3;
                } else if bytes.get(i + 1) == Some(&b'>')
                    && bytes.get(i + 2) == Some(&b'>')
                    && bytes.get(i + 3) == Some(&b'=')
                {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    fn_params_pending = false;
                    prev_pos = PrevPos::AfterOp;
                    i += 4;
                } else {
                    // Consume one `>` at a time so nested TS generic closings `>>>`
                    // charge once per bracket and decrement `angle_depth`.
                    // When `!is_ts` or when no TS `<` is open, `>` is
                    // unambiguously relational greater-than (`PrevPos::AfterOp`, regex allowed).
                    let expr = guard.top_expr_mut();
                    let was_ts_generic_close = is_ts && expr.angle_depth > 0;
                    if !was_ts_generic_close {
                        expr.in_ts_type = false;
                    }
                    expr.angle_depth = expr.angle_depth.saturating_sub(1);
                    if expr.angle_depth == 0 && expr.pending_async_generics {
                        expr.pending_async_generics = false;
                        expr.pending_async_after_generics = true;
                    }
                    prev_pos = if was_ts_generic_close {
                        PrevPos::AfterGt
                    } else {
                        PrevPos::AfterOp
                    };
                    i += 1;
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b'&' | b'|' => {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                if !guard.bump_chain(false) {
                    return false;
                }
                prev_pos = PrevPos::AfterOp;
                if bytes.get(i + 1) == Some(&b) {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    i += if bytes.get(i + 2) == Some(&b'=') {
                        3
                    } else {
                        2
                    };
                } else if bytes.get(i + 1) == Some(&b'=') {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                    expr.angle_depth = 0;
                    expr.pending_async_generics = false;
                    expr.async_arrow_params_done = false;
                    i += 2;
                } else {
                    i += 1;
                }
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
            b'@' => {
                pending_switch_header = false;
                pending_switch_body = false;
                fn_params_pending = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                {
                    let expr = guard.top_expr_mut();
                    expr.in_ts_type = false;
                    expr.ts_ternary_depth = 0;
                }
                guard.clear_transient_async_arrow();
                if !guard.bump_chain(false) {
                    return false;
                }
                prev_pos = PrevPos::AfterTsOp;
                prev_stmt_start_ident = false;
                saw_newline = false;
                i += 1;
            }
            _ => {
                if b < 0x80 {
                    i += 1;
                } else {
                    i += source[i..].chars().next().map_or(1, char::len_utf8);
                }
                if saw_newline && prev_was_class_modifier {
                    guard.top_expr_mut().pending_fn_async = false;
                }
                pending_switch_header = false;
                pending_switch_body = false;
                prev_was_async_decl = false;
                prev_was_async = false;
                pending_obj_modifier = false;
                after_export = false;
                after_export_default = false;
                prev_was_as = false;
                prev_was_class_modifier = false;
                guard.clear_transient_async_arrow();
                prev_stmt_start_ident = false;
                saw_newline = false;
            }
        }
    }
    true
}

fn is_reserved_word(name: &str) -> bool {
    matches!(
        name,
        "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "new"
            | "null"
            | "return"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
            | "let"
            | "static"
            | "implements"
            | "interface"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "eval"
            | "arguments"
    )
}

fn is_identifier_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    is_ident_start(first) && chars.all(is_ident_continue)
}

fn is_ident_start(ch: char) -> bool {
    ch == '$' || ch == '_' || ch.is_ascii_alphabetic()
}

fn is_ident_continue(ch: char) -> bool {
    ch == '$' || ch == '_' || ch.is_ascii_alphanumeric()
}

/// Strips one leading UTF-8 BOM and one leading `#!` shebang line.
#[cfg_attr(not(feature = "cjs-exports"), allow(dead_code))]
pub(crate) fn strip_bom_and_shebang(source: &str) -> &str {
    let source = source.strip_prefix('\u{FEFF}').unwrap_or(source);
    let Some(rest) = source.strip_prefix("#!") else {
        return source;
    };
    match rest.find(['\n', '\r', '\u{2028}', '\u{2029}']) {
        Some(idx) => {
            let tail = &rest[idx..];
            if let Some(after_crlf) = tail.strip_prefix("\r\n") {
                after_crlf
            } else {
                let ch = tail.chars().next().expect("matched line terminator");
                &tail[ch.len_utf8()..]
            }
        }
        None => "",
    }
}

#[cfg(feature = "cjs-exports")]
mod lex {
    use std::collections::BTreeSet;
    use std::collections::HashMap;

    use deno_ast::MediaType;
    use deno_ast::ParseParams;
    use deno_ast::parse_module;
    use deno_ast::parse_script;
    use std::collections::BTreeMap;

    use deno_ast::swc::ast::ArrowFunctionBody;
    use deno_ast::swc::ast::AssignTarget;
    use deno_ast::swc::ast::BinaryOp;
    use deno_ast::swc::ast::CallExpr;
    use deno_ast::swc::ast::Callee;
    use deno_ast::swc::ast::Decl;
    use deno_ast::swc::ast::Expr;
    use deno_ast::swc::ast::ForHead;
    use deno_ast::swc::ast::Lit;
    use deno_ast::swc::ast::MemberExpr;
    use deno_ast::swc::ast::MemberProp;
    use deno_ast::swc::ast::ModuleDecl;
    use deno_ast::swc::ast::ModuleItem;
    use deno_ast::swc::ast::ObjectLit;
    use deno_ast::swc::ast::ObjectPatProp;
    use deno_ast::swc::ast::Pat;
    use deno_ast::swc::ast::Program;
    use deno_ast::swc::ast::Prop;
    use deno_ast::swc::ast::PropName;
    use deno_ast::swc::ast::PropOrSpread;
    use deno_ast::swc::ast::SimpleAssignTarget;
    use deno_ast::swc::ast::Stmt;
    use deno_ast::swc::ast::VarDeclKind;
    use deno_ast::swc::ast::VarDeclOrExpr;
    use deno_ast::swc::ast::VarDeclarator;

    use super::{CjsReexportTarget, is_facade_export_name, strip_bom_and_shebang};

    /// Static names plus relative star-reexport specifiers from one CJS file.
    pub struct CjsExportScan {
        /// Facade-safe names assigned in this file, sorted.
        pub names: Vec<String>,
        /// Relative `require()` targets of `__exportStar` / `__export` /
        /// `Object.assign(exports, require(...))`, in source order.
        pub reexports: Vec<String>,
    }

    /// Collects static top-level CommonJS export names.
    ///
    /// The source is wrapped as a function so `return` is legal, then parsed
    /// with `deno_ast::parse_script`. Only the wrapper function's statement
    /// list is walked, plus the body of a UMD factory whose parameter is
    /// named `exports`. Nested functions, arrows, and methods are not entered.
    /// A parse failure returns an empty list; evaluation still reports the
    /// syntax error.
    pub fn extract_cjs_named_exports(source: &str) -> Vec<String> {
        scan_cjs_exports(source).names
    }

    /// Like [`extract_cjs_named_exports`], and also records relative re-exports.
    ///
    /// Re-export specifiers are not resolved here. The loader follows them
    /// inside the same package, with a depth and file cap.
    pub fn scan_cjs_exports(source: &str) -> CjsExportScan {
        let empty = CjsExportScan {
            names: Vec::new(),
            reexports: Vec::new(),
        };
        if !super::export_parse_within_limits(source) {
            return empty;
        }
        let cleaned = strip_bom_and_shebang(source);
        let wrapped = format!(
            "(function(exports, require, module, __filename, __dirname) {{\n{cleaned}\n}});"
        );
        let Ok(specifier) = deno_ast::ModuleSpecifier::parse("file:///vaeljs-cjs-exports.js")
        else {
            return empty;
        };
        let Ok(parsed) = parse_script(ParseParams {
            specifier,
            text: wrapped.into(),
            media_type: MediaType::JavaScript,
            capture_tokens: false,
            scope_analysis: false,
            maybe_syntax: None,
        }) else {
            return empty;
        };
        let program = parsed.program();
        let Program::Script(script) = program.as_ref() else {
            return empty;
        };
        let Some(stmts) = wrapper_stmts(script) else {
            return empty;
        };
        let mut state = WalkState::default();
        let mut budget = WalkBudget::default();
        for stmt in stmts {
            if budget.exhausted() {
                break;
            }
            collect_stmt(stmt, &mut state, &mut budget, 0);
        }
        state.finish()
    }

    /// Maximum re-export chain depth followed by [`named_exports_following_resolved`].
    pub const CJS_REEXPORT_MAX_DEPTH: usize = 16;
    /// Maximum files visited by [`named_exports_following_resolved`], including the root.
    pub const CJS_REEXPORT_MAX_FILES: usize = 64;
    /// Maximum re-export edge resolution attempts (including misses and duplicates).
    pub const MAX_REEXPORT_ATTEMPTS: usize = 128;
    /// Maximum cumulative bytes read across re-export discovery (4 MiB).
    pub const MAX_REEXPORT_TOTAL_BYTES: usize = 4 * 1024 * 1024;

    trait ChildFollow {
        fn resolve(&mut self, parent: &str, spec: &str) -> Option<CjsReexportTarget>;
        fn read(&mut self, key: &str) -> Option<String>;
        fn clear_pending(&mut self) {}
    }

    struct SplitFollow<R, D> {
        resolve_fn: R,
        read_fn: D,
    }

    impl<R, D> ChildFollow for SplitFollow<R, D>
    where
        R: FnMut(&str, &str) -> Option<CjsReexportTarget>,
        D: FnMut(&str) -> Option<String>,
    {
        fn resolve(&mut self, parent: &str, spec: &str) -> Option<CjsReexportTarget> {
            (self.resolve_fn)(parent, spec)
        }

        fn read(&mut self, key: &str) -> Option<String> {
            (self.read_fn)(key)
        }
    }

    struct CombinedFollow<F> {
        load_fn: F,
        pending: Option<(String, String)>,
    }

    impl<F> ChildFollow for CombinedFollow<F>
    where
        F: FnMut(&str, &str) -> Option<(String, String)>,
    {
        fn resolve(&mut self, parent: &str, spec: &str) -> Option<CjsReexportTarget> {
            self.pending = None;
            let (child_key, child_source) = (self.load_fn)(parent, spec)?;
            let declared_bytes = child_source.len() as u64;
            self.pending = Some((child_key.clone(), child_source));
            Some(CjsReexportTarget {
                key: child_key,
                declared_bytes,
            })
        }

        fn read(&mut self, key: &str) -> Option<String> {
            let (pending_key, child_source) = self.pending.take()?;
            (pending_key == key).then_some(child_source)
        }

        fn clear_pending(&mut self) {
            self.pending = None;
        }
    }

    /// Best-effort static export names from `root_source` plus relative CJS
    /// re-exports resolved before reading child bytes.
    ///
    /// # Result guarantees
    ///
    /// Returns a **sorted, deduplicated** list of facade-safe export names
    /// (filtering out `"default"`, reserved words, internal facade bindings, and
    /// non-`IdentifierName` strings). Discovery is **best-effort** and may be
    /// incomplete:
    ///
    /// - If a file fails preflight structural screening, exceeds
    ///   [`MAX_CJS_EXPORT_SOURCE_BYTES`](super::MAX_CJS_EXPORT_SOURCE_BYTES) (2 MiB), or fails to parse as a
    ///   script, scanning that file produces an **empty** scan (no error is
    ///   returned; evaluation still surfaces syntax errors).
    /// - If the in-file AST walk hits its depth (64) or visit (50,000) budget,
    ///   already-discovered names in that file are retained while deeper or
    ///   subsequent subtrees are truncated.
    /// - Re-export traversal stops per branch or globally at
    ///   [`CJS_REEXPORT_MAX_DEPTH`] (16), [`CJS_REEXPORT_MAX_FILES`] (64,
    ///   including the root), [`MAX_REEXPORT_ATTEMPTS`] (128, counting misses
    ///   and duplicates), [`MAX_CJS_EXPORT_SOURCE_BYTES`](super::MAX_CJS_EXPORT_SOURCE_BYTES) (2 MiB per child),
    ///   and [`MAX_REEXPORT_TOTAL_BYTES`] (4 MiB cumulative child bytes;
    ///   `root_source` is excluded from the cumulative cap). Previously
    ///   collected names are preserved when a follow limit is reached.
    ///
    /// # Callback contract
    ///
    /// - `resolve_child(parent_key, specifier)` resolves a relative specifier
    ///   to a [`CjsReexportTarget`] carrying a canonical deduplication `key`
    ///   and `declared_bytes` from trusted manifest metadata **without**
    ///   opening or hashing child file contents. Returning `None` signals a
    ///   miss (there is no separate error channel; misses still count toward
    ///   [`MAX_REEXPORT_ATTEMPTS`]).
    /// - **Caller package-confinement responsibility:** `resolve_child` must
    ///   enforce package boundaries and reject paths escaping the package
    ///   before returning a canonical key; this function performs no path or
    ///   URL normalization.
    /// - Duplicate canonical `key`s, misses, single files with
    ///   `declared_bytes > MAX_CJS_EXPORT_SOURCE_BYTES`, and files that would
    ///   push cumulative bytes above [`MAX_REEXPORT_TOTAL_BYTES`] are skipped
    ///   without calling `read_child`.
    /// - `read_child(child_key)` returns verified UTF-8 source for the
    ///   canonical `child_key` (or `None` on I/O, verification, or UTF-8 miss,
    ///   which still consumes one file slot). If the actual returned string
    ///   exceeds `declared_bytes`, the excess is charged against the
    ///   cumulative byte budget.
    ///
    /// # Example
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// use vaeljs_module_policy::{CjsReexportTarget, named_exports_following_resolved};
    ///
    /// let files: BTreeMap<&str, &str> = BTreeMap::from([
    ///     ("npm://host/pkg/1.0.0/0/sub.js", "exports.b = 1;\nexports.a = 2;\n"),
    /// ]);
    /// let names = named_exports_following_resolved(
    ///     "npm://host/pkg/1.0.0/0/index.js",
    ///     "exports.root = 1;\n__exportStar(require(\"./sub\"), exports);\n",
    ///     |_parent, spec| {
    ///         (spec == "./sub").then(|| CjsReexportTarget {
    ///             key: "npm://host/pkg/1.0.0/0/sub.js".to_owned(),
    ///             declared_bytes: files["npm://host/pkg/1.0.0/0/sub.js"].len() as u64,
    ///         })
    ///     },
    ///     |key| files.get(key).map(|src| (*src).to_owned()),
    /// );
    /// assert_eq!(names, vec!["a", "b", "root"]);
    /// ```
    pub fn named_exports_following_resolved(
        root_key: &str,
        root_source: &str,
        resolve_child: impl FnMut(&str, &str) -> Option<CjsReexportTarget>,
        read_child: impl FnMut(&str) -> Option<String>,
    ) -> Vec<String> {
        let mut follow = SplitFollow {
            resolve_fn: resolve_child,
            read_fn: read_child,
        };
        named_exports_following_impl(root_key, root_source, &mut follow)
    }

    /// Names from `root_source` plus relative CJS re-exports `load_child` can open.
    ///
    /// `load_child(parent_key, specifier)` returns the canonical child key and
    /// UTF-8 source. Because `load_child` loads source bytes before the byte
    /// caps can inspect `declared_bytes`, prefer
    /// [`named_exports_following_resolved`] when manifest sizes are known
    /// ahead of reading. At most one pending child string is staged in memory
    /// and is cleared immediately on read or rejection.
    pub fn named_exports_following(
        root_key: &str,
        root_source: &str,
        load_child: impl FnMut(&str, &str) -> Option<(String, String)>,
    ) -> Vec<String> {
        let mut follow = CombinedFollow {
            load_fn: load_child,
            pending: None,
        };
        named_exports_following_impl(root_key, root_source, &mut follow)
    }

    fn named_exports_following_impl(
        root_key: &str,
        root_source: &str,
        follow: &mut dyn ChildFollow,
    ) -> Vec<String> {
        let mut names = BTreeSet::new();
        let mut seen = BTreeSet::new();
        seen.insert(root_key.to_owned());
        let mut files = 1usize;
        let mut attempts = 0usize;
        let mut total_bytes = 0u64;
        let mut stack = vec![(root_key.to_owned(), root_source.to_owned(), 0usize)];
        while let Some((key, source, depth)) = stack.pop() {
            let scan = scan_cjs_exports(&source);
            names.extend(scan.names);
            if depth >= CJS_REEXPORT_MAX_DEPTH
                || files >= CJS_REEXPORT_MAX_FILES
                || attempts >= MAX_REEXPORT_ATTEMPTS
                || total_bytes >= MAX_REEXPORT_TOTAL_BYTES as u64
            {
                continue;
            }
            for spec in scan.reexports {
                if files >= CJS_REEXPORT_MAX_FILES
                    || attempts >= MAX_REEXPORT_ATTEMPTS
                    || total_bytes >= MAX_REEXPORT_TOTAL_BYTES as u64
                {
                    break;
                }
                attempts += 1;
                let Some(target) = follow.resolve(&key, &spec) else {
                    continue;
                };
                if !seen.insert(target.key.clone()) {
                    follow.clear_pending();
                    continue;
                }
                if target.declared_bytes > super::MAX_CJS_EXPORT_SOURCE_BYTES as u64 {
                    follow.clear_pending();
                    continue;
                }
                let Some(next_total) = total_bytes.checked_add(target.declared_bytes) else {
                    follow.clear_pending();
                    continue;
                };
                if next_total > MAX_REEXPORT_TOTAL_BYTES as u64 {
                    follow.clear_pending();
                    continue;
                }
                files += 1;
                total_bytes = next_total;
                let Some(child_source) = follow.read(&target.key) else {
                    follow.clear_pending();
                    continue;
                };
                let actual_len = child_source.len() as u64;
                if actual_len > target.declared_bytes {
                    total_bytes = total_bytes.saturating_add(actual_len - target.declared_bytes);
                }
                stack.push((target.key, child_source, depth + 1));
            }
        }
        names.into_iter().collect()
    }

    /// Returns whether `source` parses as an ES module with a top-level
    /// `import` or `export` declaration.
    ///
    /// Used by Phase 2B only for an `EsmImport` of a `.js` file that
    /// [`crate::npm_load_kind`] classified as CommonJS (for example
    /// `fflate/esm/browser.js`). Never call this for `.cjs`, and never for
    /// `CjsRequire`. A parse failure returns `false`.
    pub fn looks_like_esm_syntax(source: &str) -> bool {
        if !super::module_js_parse_within_limits(source) {
            return false;
        }
        let cleaned = strip_bom_and_shebang(source);
        let Ok(specifier) = deno_ast::ModuleSpecifier::parse("file:///vaeljs-cjs-exports.js")
        else {
            return false;
        };
        let Ok(parsed) = parse_module(ParseParams {
            specifier,
            text: cleaned.into(),
            media_type: MediaType::JavaScript,
            capture_tokens: false,
            scope_analysis: false,
            maybe_syntax: None,
        }) else {
            return false;
        };
        let program = parsed.program();
        let Program::Module(module) = program.as_ref() else {
            return false;
        };
        module.body.iter().any(|item| {
            matches!(
                item,
                ModuleItem::ModuleDecl(
                    ModuleDecl::Import(_)
                        | ModuleDecl::ExportDecl(_)
                        | ModuleDecl::ExportNamed(_)
                        | ModuleDecl::ExportDefaultDecl(_)
                        | ModuleDecl::ExportDefaultExpr(_)
                        | ModuleDecl::ExportAll(_)
                )
            )
        })
    }

    fn wrapper_stmts(script: &deno_ast::swc::ast::Script) -> Option<&[Stmt]> {
        let stmt = script.body.first()?;
        let Stmt::Expr(expr_stmt) = stmt else {
            return None;
        };
        let mut expr = expr_stmt.expr.as_ref();
        loop {
            match expr {
                Expr::Paren(paren) => expr = paren.expr.as_ref(),
                Expr::Fn(fn_expr) => {
                    return fn_expr
                        .function
                        .body
                        .as_ref()
                        .map(|body| body.stmts.as_slice());
                }
                _ => return None,
            }
        }
    }

    #[derive(Default)]
    struct WalkBudget {
        visits: usize,
    }

    impl WalkBudget {
        fn enter(&mut self, depth: usize) -> bool {
            if depth > MAX_WALK_DEPTH || self.visits >= MAX_WALK_VISITS {
                return false;
            }
            self.visits += 1;
            true
        }

        fn tick(&mut self) -> bool {
            if self.visits >= MAX_WALK_VISITS {
                return false;
            }
            self.visits += 1;
            true
        }

        fn exhausted(&self) -> bool {
            self.visits >= MAX_WALK_VISITS
        }
    }

    const MAX_WALK_DEPTH: usize = 64;
    const MAX_WALK_VISITS: usize = 50_000;

    #[derive(Default)]
    struct WalkState {
        names: BTreeSet<String>,
        reexports: Vec<String>,
        seen_reexports: BTreeSet<String>,
        aliases: BTreeMap<String, String>,
        export_bags: BTreeMap<String, BTreeSet<String>>,
        exported_bags: BTreeSet<String>,
    }

    impl WalkState {
        fn finish(mut self) -> CjsExportScan {
            for bag_ident in &self.exported_bags {
                if let Some(keys) = self.export_bags.get(bag_ident) {
                    for key in keys {
                        consider(&mut self.names, key);
                    }
                }
            }
            CjsExportScan {
                names: self.names.into_iter().collect(),
                reexports: self.reexports,
            }
        }
    }

    fn collect_stmt(stmt: &Stmt, state: &mut WalkState, budget: &mut WalkBudget, depth: usize) {
        if !budget.enter(depth) {
            return;
        }
        match stmt {
            Stmt::Expr(expr_stmt) => {
                collect_expr(expr_stmt.expr.as_ref(), false, state, budget, depth + 1);
            }
            Stmt::Decl(Decl::Var(var)) => {
                for declarator in &var.decls {
                    if !budget.tick() {
                        return;
                    }
                    if let Some(init) = &declarator.init {
                        if let (Some(binding), Some(spec)) = (
                            binding_ident(&declarator.name),
                            require_specifier(init.as_ref()),
                        ) && is_relative_reexport(spec)
                        {
                            state.aliases.insert(binding, spec.to_owned());
                        }
                        collect_expr(init.as_ref(), false, state, budget, depth + 1);
                    }
                }
            }
            Stmt::Block(block) => {
                for inner in &block.stmts {
                    if budget.exhausted() {
                        return;
                    }
                    collect_stmt(inner, state, budget, depth + 1);
                }
            }
            Stmt::If(if_stmt) => {
                collect_expr(if_stmt.test.as_ref(), false, state, budget, depth + 1);
                collect_stmt(if_stmt.cons.as_ref(), state, budget, depth + 1);
                if let Some(alt) = &if_stmt.alt {
                    collect_stmt(alt.as_ref(), state, budget, depth + 1);
                }
            }
            Stmt::Try(try_stmt) => {
                for inner in &try_stmt.block.stmts {
                    if budget.exhausted() {
                        return;
                    }
                    collect_stmt(inner, state, budget, depth + 1);
                }
                if let Some(handler) = &try_stmt.handler {
                    for inner in &handler.body.stmts {
                        if budget.exhausted() {
                            return;
                        }
                        collect_stmt(inner, state, budget, depth + 1);
                    }
                }
                if let Some(finalizer) = &try_stmt.finalizer {
                    for inner in &finalizer.stmts {
                        if budget.exhausted() {
                            return;
                        }
                        collect_stmt(inner, state, budget, depth + 1);
                    }
                }
            }
            Stmt::Return(ret) => {
                if let Some(arg) = &ret.arg {
                    collect_expr(arg.as_ref(), false, state, budget, depth + 1);
                }
            }
            _ => {}
        }
    }

    fn collect_expr(
        expr: &Expr,
        is_exports_rhs: bool,
        state: &mut WalkState,
        budget: &mut WalkBudget,
        depth: usize,
    ) {
        if !budget.enter(depth) {
            return;
        }
        match expr {
            Expr::Paren(paren) => {
                collect_expr(
                    paren.expr.as_ref(),
                    is_exports_rhs,
                    state,
                    budget,
                    depth + 1,
                );
            }
            Expr::Seq(seq) => {
                let last_idx = seq.exprs.len().saturating_sub(1);
                for (idx, item) in seq.exprs.iter().enumerate() {
                    if budget.exhausted() {
                        return;
                    }
                    collect_expr(
                        item.as_ref(),
                        is_exports_rhs && idx == last_idx,
                        state,
                        budget,
                        depth + 1,
                    );
                }
            }
            Expr::Unary(unary) => {
                collect_expr(unary.arg.as_ref(), false, state, budget, depth + 1);
            }
            Expr::Bin(bin) => {
                let (left_exports, right_exports) = if is_exports_rhs {
                    match bin.op {
                        BinaryOp::LogicalOr | BinaryOp::NullishCoalescing => (true, true),
                        BinaryOp::LogicalAnd => (false, true),
                        _ => (false, false),
                    }
                } else {
                    (false, false)
                };
                collect_expr(bin.left.as_ref(), left_exports, state, budget, depth + 1);
                collect_expr(bin.right.as_ref(), right_exports, state, budget, depth + 1);
            }
            Expr::Cond(cond) => {
                collect_expr(cond.test.as_ref(), false, state, budget, depth + 1);
                collect_expr(cond.cons.as_ref(), is_exports_rhs, state, budget, depth + 1);
                collect_expr(cond.alt.as_ref(), is_exports_rhs, state, budget, depth + 1);
            }
            Expr::Assign(assign) => {
                let rhs_is_exports = if let Some(member) = assign_member(&assign.left) {
                    if let Some(key) = export_property_key(member) {
                        consider(&mut state.names, &key);
                        false
                    } else if let Some(bag) = member_obj_ident(member) {
                        // Self-properties on a value that is (or becomes)
                        // `module.exports`: `module.exports = Foo; Foo.Foo =
                        // Foo;`. Recorded on the bag like `defineProperty`
                        // targets and kept only if the bag is exported;
                        // assignments on ordinary locals and on
                        // `Foo.prototype` are never promoted.
                        if let Some(key) = member_key(&member.prop) {
                            consider(state.export_bags.entry(bag).or_default(), &key);
                        }
                        is_module_exports(member)
                    } else {
                        is_module_exports(member)
                    }
                } else {
                    is_exports_rhs
                        && matches!(
                            &assign.left,
                            AssignTarget::Simple(SimpleAssignTarget::Ident(ident))
                            if ident.id.sym.as_str() == "exports"
                        )
                };
                collect_expr(
                    assign.right.as_ref(),
                    rhs_is_exports,
                    state,
                    budget,
                    depth + 1,
                );
            }
            Expr::Object(object) if is_exports_rhs => {
                collect_object_keys(object, &mut state.names, budget);
            }
            Expr::Ident(ident) if is_exports_rhs => {
                if let Some(spec) = state.aliases.get(ident.sym.as_str()).cloned() {
                    note_reexport_spec(&spec, state);
                }
                state.exported_bags.insert(ident.sym.to_string());
            }
            Expr::Call(call) => {
                if is_exports_rhs {
                    note_require_reexport(expr, state);
                    if let Some(bag_ident) = to_commonjs_target_ident(call) {
                        state.exported_bags.insert(bag_ident.to_owned());
                    }
                }
                collect_call(call, state, budget, depth + 1);
            }
            _ => {}
        }
    }

    fn collect_call(call: &CallExpr, state: &mut WalkState, budget: &mut WalkBudget, depth: usize) {
        collect_define_property(call, state);
        collect_define_properties(call, state, budget);
        collect_define_getter_setter(call, state);
        collect_assign_or_export_helper(call, state, budget);
        collect_keys_for_each_reexport(call, state, budget, depth);
        walk_umd_factory(call, state, budget, depth);
        walk_iife(call, state, budget, depth);
        walk_webpack_entry(call, state, budget, depth);
    }

    /// Records `exports.__defineGetter__("name", fn)` (and the setter and
    /// exported-bag forms), as used by legacy packages such as `jju`:
    /// `module.exports.__defineGetter__('parse', function () { ... })`.
    fn collect_define_getter_setter(call: &CallExpr, state: &mut WalkState) {
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        let Expr::Member(member) = unwrap_paren(callee.as_ref()) else {
            return;
        };
        if !matches!(
            member_name(&member.prop),
            Some("__defineGetter__" | "__defineSetter__")
        ) {
            return;
        }
        let Some(key_arg) = call.args.first() else {
            return;
        };
        if key_arg.spread.is_some() {
            return;
        }
        let Expr::Lit(Lit::Str(text)) = unwrap_paren(key_arg.expr.as_ref()) else {
            return;
        };
        let Some(key) = text.value.as_str() else {
            return;
        };
        let target_expr = unwrap_paren(member.obj.as_ref());
        if is_exports_target(target_expr) {
            consider(&mut state.names, key);
        } else if let Expr::Ident(ident) = target_expr {
            consider(
                state.export_bags.entry(ident.sym.to_string()).or_default(),
                key,
            );
        }
    }

    fn to_commonjs_target_ident(call: &CallExpr) -> Option<&str> {
        let Callee::Expr(callee) = &call.callee else {
            return None;
        };
        if helper_name(callee.as_ref()) != Some("__toCommonJS") {
            return None;
        }
        let first = call.args.first()?;
        if first.spread.is_some() {
            return None;
        }
        match unwrap_paren(first.expr.as_ref()) {
            Expr::Ident(ident) => Some(ident.sym.as_str()),
            _ => None,
        }
    }

    fn assign_member(target: &AssignTarget) -> Option<&MemberExpr> {
        let AssignTarget::Simple(simple) = target else {
            return None;
        };
        match simple {
            SimpleAssignTarget::Member(member) => Some(member),
            SimpleAssignTarget::Paren(paren) => match unwrap_paren(paren.expr.as_ref()) {
                Expr::Member(member) => Some(member),
                _ => None,
            },
            _ => None,
        }
    }

    fn export_property_key(member: &MemberExpr) -> Option<String> {
        if is_exports_ident(member.obj.as_ref()) || is_module_exports_expr(member.obj.as_ref()) {
            return member_key(&member.prop);
        }
        None
    }

    fn is_module_exports(member: &MemberExpr) -> bool {
        is_module_exports_expr_member(member)
    }

    fn is_module_exports_expr(expr: &Expr) -> bool {
        match unwrap_paren(expr) {
            Expr::Member(member) => is_module_exports_expr_member(member),
            _ => false,
        }
    }

    fn is_module_exports_expr_member(member: &MemberExpr) -> bool {
        is_ident(member.obj.as_ref(), "module") && member_name(&member.prop) == Some("exports")
    }

    fn member_obj_ident(member: &MemberExpr) -> Option<String> {
        match unwrap_paren(member.obj.as_ref()) {
            Expr::Ident(ident) => Some(ident.sym.to_string()),
            _ => None,
        }
    }

    fn is_exports_ident(expr: &Expr) -> bool {
        is_ident(expr, "exports")
    }

    fn is_ident(expr: &Expr, expected: &str) -> bool {
        matches!(unwrap_paren(expr), Expr::Ident(ident) if ident.sym.as_str() == expected)
    }

    fn member_name(prop: &MemberProp) -> Option<&str> {
        match prop {
            MemberProp::Ident(ident) => Some(ident.sym.as_str()),
            MemberProp::Computed(computed) => match unwrap_paren(computed.expr.as_ref()) {
                Expr::Lit(Lit::Str(text)) => text.value.as_str(),
                _ => None,
            },
            MemberProp::PrivateName(_) => None,
        }
    }

    fn member_key(prop: &MemberProp) -> Option<String> {
        member_name(prop).map(str::to_owned)
    }

    fn collect_object_keys(
        object: &ObjectLit,
        names: &mut BTreeSet<String>,
        budget: &mut WalkBudget,
    ) {
        for prop in &object.props {
            if !budget.tick() {
                return;
            }
            let PropOrSpread::Prop(prop) = prop else {
                continue;
            };
            let key = match prop.as_ref() {
                Prop::Shorthand(ident) => Some(ident.sym.to_string()),
                Prop::Assign(assign) => Some(assign.key.sym.to_string()),
                Prop::KeyValue(kv) => prop_name(&kv.key),
                Prop::Method(method) => prop_name(&method.key),
                Prop::Getter(getter) => prop_name(&getter.key),
                Prop::Setter(setter) => prop_name(&setter.key),
            };
            if let Some(key) = key {
                consider(names, &key);
            }
        }
    }

    fn prop_name(name: &PropName) -> Option<String> {
        match name {
            PropName::Ident(ident) => Some(ident.sym.to_string()),
            PropName::Str(text) => text.value.as_str().map(str::to_owned),
            PropName::Num(_) | PropName::BigInt(_) | PropName::Computed(_) => None,
        }
    }

    fn collect_define_property(call: &deno_ast::swc::ast::CallExpr, state: &mut WalkState) {
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        let Expr::Member(member) = unwrap_paren(callee.as_ref()) else {
            return;
        };
        if !is_ident(member.obj.as_ref(), "Object")
            || member_name(&member.prop) != Some("defineProperty")
        {
            return;
        }
        let Some(target) = call.args.first() else {
            return;
        };
        let Some(key_arg) = call.args.get(1) else {
            return;
        };
        if target.spread.is_some() || key_arg.spread.is_some() {
            return;
        }
        let Expr::Lit(Lit::Str(text)) = unwrap_paren(key_arg.expr.as_ref()) else {
            return;
        };
        let Some(key) = text.value.as_str() else {
            return;
        };
        let target_expr = unwrap_paren(target.expr.as_ref());
        if is_exports_target(target_expr) {
            consider(&mut state.names, key);
        } else if let Expr::Ident(ident) = target_expr {
            consider(
                state.export_bags.entry(ident.sym.to_string()).or_default(),
                key,
            );
        }
    }

    fn collect_define_properties(call: &CallExpr, state: &mut WalkState, budget: &mut WalkBudget) {
        let Some(target) = exports_method_target(call, "Object", "defineProperties") else {
            return;
        };
        let Some(desc) = call.args.get(1) else {
            return;
        };
        if target.spread.is_some() || desc.spread.is_some() {
            return;
        }
        let Expr::Object(object) = unwrap_paren(desc.expr.as_ref()) else {
            return;
        };
        let target_expr = unwrap_paren(target.expr.as_ref());
        if is_exports_target(target_expr) {
            collect_object_keys(object, &mut state.names, budget);
        } else if let Expr::Ident(ident) = target_expr {
            collect_object_keys(
                object,
                state.export_bags.entry(ident.sym.to_string()).or_default(),
                budget,
            );
        }
    }

    fn collect_assign_or_export_helper(
        call: &CallExpr,
        state: &mut WalkState,
        budget: &mut WalkBudget,
    ) {
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        let callee = unwrap_paren(callee.as_ref());
        if is_member_call(callee, "Object", "assign") {
            let Some(target) = call.args.first() else {
                return;
            };
            if target.spread.is_some() {
                return;
            }
            let target_expr = unwrap_paren(target.expr.as_ref());
            if is_exports_target(target_expr) {
                for arg in call.args.iter().skip(1) {
                    if !budget.tick() {
                        return;
                    }
                    if arg.spread.is_some() {
                        continue;
                    }
                    note_require_reexport(arg.expr.as_ref(), state);
                    if let Expr::Object(object) = unwrap_paren(arg.expr.as_ref()) {
                        collect_object_keys(object, &mut state.names, budget);
                    }
                }
            } else if let Expr::Ident(ident) = target_expr {
                let bag = state.export_bags.entry(ident.sym.to_string()).or_default();
                for arg in call.args.iter().skip(1) {
                    if !budget.tick() {
                        return;
                    }
                    if arg.spread.is_some() {
                        continue;
                    }
                    if let Expr::Object(object) = unwrap_paren(arg.expr.as_ref()) {
                        collect_object_keys(object, bag, budget);
                    }
                }
            }
            return;
        }
        let Some(helper) = helper_name(callee) else {
            return;
        };
        if helper != "__exportStar" && helper != "__export" {
            return;
        }
        let Some(first) = call.args.first() else {
            return;
        };
        if first.spread.is_some() {
            return;
        }
        let first_expr = unwrap_paren(first.expr.as_ref());
        if is_exports_target(first_expr) {
            if let Some(second) = call.args.get(1)
                && second.spread.is_none()
                && let Expr::Object(object) = unwrap_paren(second.expr.as_ref())
            {
                collect_object_keys(object, &mut state.names, budget);
            }
            return;
        }
        if helper == "__export"
            && let Expr::Ident(ident) = first_expr
            && let Some(second) = call.args.get(1)
            && second.spread.is_none()
            && let Expr::Object(object) = unwrap_paren(second.expr.as_ref())
        {
            collect_object_keys(
                object,
                state.export_bags.entry(ident.sym.to_string()).or_default(),
                budget,
            );
            return;
        }
        note_require_reexport(first.expr.as_ref(), state);
    }

    /// Walks a UMD factory whose parameter is named `exports`.
    ///
    /// `(function (global, factory) { factory(exports) })(this, function (exports) { ... })`
    /// and `(function (exports) { exports.md5 = md5 })(module.exports)` both hide
    /// the assignments inside a function the top-level walk would otherwise skip.
    fn walk_umd_factory(
        call: &CallExpr,
        state: &mut WalkState,
        budget: &mut WalkBudget,
        depth: usize,
    ) {
        if !budget.enter(depth) {
            return;
        }
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        let Expr::Fn(fn_expr) = unwrap_paren(callee.as_ref()) else {
            return;
        };
        if let Some(body) = fn_exports_body(unwrap_paren(callee.as_ref()))
            && call.args.iter().any(|arg| {
                arg.spread.is_none() && is_exports_producing(arg.expr.as_ref(), budget, depth + 1)
            })
        {
            walk_body(body, state, budget, depth + 1);
        }
        let mut candidates: Vec<(&str, &[Stmt])> = Vec::new();
        for (index, arg) in call.args.iter().enumerate() {
            if arg.spread.is_some() {
                continue;
            }
            let Some(body) = fn_exports_body(unwrap_paren(arg.expr.as_ref())) else {
                continue;
            };
            let Some(param) = fn_expr.function.params.get(index) else {
                continue;
            };
            let Pat::Ident(ident) = &param.pat else {
                continue;
            };
            candidates.push((ident.id.sym.as_str(), body));
        }
        if candidates.is_empty() {
            return;
        }
        let Some(callee_body) = &fn_expr.function.body else {
            return;
        };
        let candidate_names: BTreeSet<&str> = candidates.iter().map(|(name, _)| *name).collect();
        let mut invoked = BTreeSet::new();
        collect_invoked_exports_params(
            &callee_body.stmts,
            &candidate_names,
            &mut invoked,
            budget,
            depth + 1,
        );
        for (param_name, body) in candidates {
            if budget.exhausted() {
                break;
            }
            // An argument factory is an export site only when this call passes
            // `exports` into it, or the callee body invokes that parameter with
            // `exports` / `module.exports`. A bare
            // `(function () {})(function (exports) { exports.notExported = 1 })`
            // is not an export.
            if invoked.contains(param_name) {
                walk_body(body, state, budget, depth + 1);
            }
        }
    }

    /// Walks an immediately-invoked function whose parameters do not shadow
    /// the CommonJS free variables.
    ///
    /// Whole-file IIFEs such as escodegen's `(function () { ...;
    /// exports.generate = generate; ... }())` assign to the enclosing
    /// `exports` and definitely execute, so their top-level statements are
    /// export sites. A named function declaration, a function stored or
    /// passed anywhere, an async/generator function, a factory with an
    /// `exports` parameter (handled by [`walk_umd_factory`] only when the
    /// call actually passes `exports`), a parameter that binds
    /// `exports`/`module`/`require` (plain or destructured), or a body
    /// that redeclares `exports`/`module`/`require` at its top level —
    /// including through destructuring (`const { exports } = local`,
    /// `const [module] = x`) — is never entered.
    fn walk_iife(call: &CallExpr, state: &mut WalkState, budget: &mut WalkBudget, depth: usize) {
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        match unwrap_paren(callee.as_ref()) {
            Expr::Fn(fn_expr) => {
                let function = &fn_expr.function;
                if function.is_async || function.is_generator {
                    return;
                }
                if function
                    .params
                    .iter()
                    .any(|param| pat_binds_cjs_binding(&param.pat, budget, depth + 1))
                {
                    return;
                }
                let Some(body) = &function.body else {
                    return;
                };
                if body_redeclares_cjs_bindings(&body.stmts, budget, depth + 1) {
                    return;
                }
                walk_body(&body.stmts, state, budget, depth + 1);
            }
            Expr::Arrow(arrow) => {
                if arrow.is_async || arrow.is_generator {
                    return;
                }
                if arrow
                    .params
                    .iter()
                    .any(|param| pat_binds_cjs_binding(param, budget, depth + 1))
                {
                    return;
                }
                match arrow.body.as_ref() {
                    ArrowFunctionBody::FunctionBody(body) => {
                        if body_redeclares_cjs_bindings(&body.stmts, budget, depth + 1) {
                            return;
                        }
                        walk_body(&body.stmts, state, budget, depth + 1);
                    }
                    ArrowFunctionBody::Expr(expr) => {
                        walk_expr_body(expr.as_ref(), state, budget, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }

    /// Returns `true` when `pat` binds any of the CJS free-variable
    /// names, walking every bound identifier in the pattern
    /// (identifier / object / array / rest / assignment patterns).
    /// Each node debits `budget` and nesting is bounded by
    /// `MAX_WALK_DEPTH`; budget or depth exhaustion, and unrecognized
    /// patterns, fail closed as a shadow.
    fn pat_binds_cjs_binding(pat: &Pat, budget: &mut WalkBudget, depth: usize) -> bool {
        if depth > MAX_WALK_DEPTH || !budget.tick() {
            return true;
        }
        match pat {
            Pat::Ident(ident) => {
                matches!(ident.id.sym.as_str(), "exports" | "module" | "require")
            }
            Pat::Array(array) => array
                .elems
                .iter()
                .flatten()
                .any(|elem| pat_binds_cjs_binding(elem, budget, depth + 1)),
            Pat::Rest(rest) => pat_binds_cjs_binding(&rest.arg, budget, depth + 1),
            Pat::Object(object) => object.props.iter().any(|prop| match prop {
                ObjectPatProp::KeyValue(key_value) => {
                    pat_binds_cjs_binding(&key_value.value, budget, depth + 1)
                }
                ObjectPatProp::Assign(assign) => {
                    if !budget.tick() {
                        return true;
                    }
                    matches!(assign.key.id.sym.as_str(), "exports" | "module" | "require")
                }
                ObjectPatProp::Rest(rest) => pat_binds_cjs_binding(&rest.arg, budget, depth + 1),
            }),
            Pat::Assign(assign) => pat_binds_cjs_binding(&assign.left, budget, depth + 1),
            Pat::Invalid(_) | Pat::Expr(_) => true,
        }
    }

    /// Returns `true` when walking `stmts` (a function body) would
    /// target locals shadowing the CJS free variables instead of the
    /// enclosing `exports`/`module`/`require`.
    ///
    /// At the body's top level every binding form counts (`var` /
    /// `let` / `const` destructuring, function and class names). In
    /// nested statements only hoisted declarations escape their
    /// block: `var` (including `for` / `for-in` / `for-of` heads) and
    /// Annex B function declarations. Block-scoped `let`/`const`/
    /// class bindings nested in a block, branch, loop, `try`, or
    /// `switch` do not shadow assignments outside that block, so
    /// they do not count. Nested function, arrow, and class bodies
    /// are never entered — a `var exports` inside a nested function
    /// is local to that function. Budget or depth exhaustion fails
    /// closed (`true`).
    fn body_redeclares_cjs_bindings(stmts: &[Stmt], budget: &mut WalkBudget, depth: usize) -> bool {
        stmts
            .iter()
            .any(|stmt| stmt_redeclares_cjs_binding(stmt, budget, depth, false))
    }

    fn stmt_redeclares_cjs_binding(
        stmt: &Stmt,
        budget: &mut WalkBudget,
        depth: usize,
        nested: bool,
    ) -> bool {
        if depth > MAX_WALK_DEPTH || !budget.tick() {
            return true;
        }
        match stmt {
            Stmt::Decl(Decl::Var(var)) => {
                if nested && var.kind != VarDeclKind::Var {
                    return false;
                }
                var_decl_redeclares_cjs_bindings(var.decls.as_slice(), budget, depth)
            }
            Stmt::Decl(Decl::Fn(fn_decl)) => {
                // Never recurse into the nested function's body. At any
                // level a CJS-named function shadows (top-level binding
                // or Annex B hoisting out of a nested block).
                matches!(fn_decl.ident.sym.as_str(), "exports" | "module" | "require")
            }
            Stmt::Decl(Decl::Class(class_decl)) => {
                // Block-scoped when nested; never recurse into the class.
                !nested
                    && matches!(
                        class_decl.ident.sym.as_str(),
                        "exports" | "module" | "require"
                    )
            }
            Stmt::Block(block) => block
                .stmts
                .iter()
                .any(|inner| stmt_redeclares_cjs_binding(inner, budget, depth + 1, true)),
            Stmt::If(if_stmt) => {
                stmt_redeclares_cjs_binding(if_stmt.cons.as_ref(), budget, depth + 1, true)
                    || if_stmt.alt.as_ref().is_some_and(|alt| {
                        stmt_redeclares_cjs_binding(alt.as_ref(), budget, depth + 1, true)
                    })
            }
            Stmt::For(for_stmt) => {
                let init_redeclares = match &for_stmt.init {
                    Some(VarDeclOrExpr::VarDecl(var)) if var.kind == VarDeclKind::Var => {
                        var_decl_redeclares_cjs_bindings(var.decls.as_slice(), budget, depth)
                    }
                    _ => false,
                };
                init_redeclares
                    || stmt_redeclares_cjs_binding(for_stmt.body.as_ref(), budget, depth + 1, true)
            }
            Stmt::ForIn(for_stmt) => {
                for_head_redeclares_cjs_binding(&for_stmt.left, budget, depth)
                    || stmt_redeclares_cjs_binding(for_stmt.body.as_ref(), budget, depth + 1, true)
            }
            Stmt::ForOf(for_stmt) => {
                for_head_redeclares_cjs_binding(&for_stmt.left, budget, depth)
                    || stmt_redeclares_cjs_binding(for_stmt.body.as_ref(), budget, depth + 1, true)
            }
            Stmt::While(while_stmt) => {
                stmt_redeclares_cjs_binding(while_stmt.body.as_ref(), budget, depth + 1, true)
            }
            Stmt::DoWhile(do_stmt) => {
                stmt_redeclares_cjs_binding(do_stmt.body.as_ref(), budget, depth + 1, true)
            }
            Stmt::Try(try_stmt) => {
                try_stmt
                    .block
                    .stmts
                    .iter()
                    .any(|inner| stmt_redeclares_cjs_binding(inner, budget, depth + 1, true))
                    || try_stmt.handler.as_ref().is_some_and(|handler| {
                        handler.body.stmts.iter().any(|inner| {
                            stmt_redeclares_cjs_binding(inner, budget, depth + 1, true)
                        })
                    })
                    || try_stmt.finalizer.as_ref().is_some_and(|fin| {
                        fin.stmts.iter().any(|inner| {
                            stmt_redeclares_cjs_binding(inner, budget, depth + 1, true)
                        })
                    })
            }
            Stmt::Switch(switch_stmt) => switch_stmt.cases.iter().any(|case| {
                case.cons
                    .iter()
                    .any(|inner| stmt_redeclares_cjs_binding(inner, budget, depth + 1, true))
            }),
            Stmt::With(with_stmt) => {
                stmt_redeclares_cjs_binding(with_stmt.body.as_ref(), budget, depth + 1, true)
            }
            Stmt::Labeled(labeled_stmt) => {
                stmt_redeclares_cjs_binding(labeled_stmt.body.as_ref(), budget, depth + 1, true)
            }
            // Expressions (including nested `FnExpr` / arrows / classes)
            // and all other statements introduce no hoisted binding
            // beyond those handled above and are never entered.
            _ => false,
        }
    }

    fn var_decl_redeclares_cjs_bindings(
        decls: &[VarDeclarator],
        budget: &mut WalkBudget,
        depth: usize,
    ) -> bool {
        decls
            .iter()
            .any(|decl| pat_binds_cjs_binding(&decl.name, budget, depth + 1))
    }

    fn for_head_redeclares_cjs_binding(
        left: &ForHead,
        budget: &mut WalkBudget,
        depth: usize,
    ) -> bool {
        match left {
            ForHead::VarDecl(var) if var.kind == VarDeclKind::Var => {
                var_decl_redeclares_cjs_bindings(var.decls.as_slice(), budget, depth)
            }
            _ => false,
        }
    }

    fn walk_expr_body(expr: &Expr, state: &mut WalkState, budget: &mut WalkBudget, depth: usize) {
        let mut inner = WalkState::default();
        collect_expr(expr, false, &mut inner, budget, depth);
        let finished = inner.finish();
        state.names.extend(finished.names);
        for spec in finished.reexports {
            note_reexport_spec(&spec, state);
        }
    }

    /// Records a static barrel re-export:
    /// `Object.keys(require("./child")).forEach(function (key) {
    ///   Object.defineProperty(exports, key, { get: ... });
    /// })`, including the alias form `var child = require("./child");
    /// Object.keys(child).forEach(k => { exports[k] = child[k]; })` used
    /// throughout `@babel/types`. The child specifier must be a relative
    /// `require()` (directly or through a recorded alias), the callback
    /// must be a plain non-async function whose parameters do not shadow
    /// `exports`/`module`/`require`, and its body must export the
    /// callback's key parameter. The named-export follower then merges
    /// the child's names under the usual depth/file/byte budgets.
    fn collect_keys_for_each_reexport(
        call: &CallExpr,
        state: &mut WalkState,
        budget: &mut WalkBudget,
        depth: usize,
    ) {
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        let Expr::Member(member) = unwrap_paren(callee.as_ref()) else {
            return;
        };
        if member_name(&member.prop) != Some("forEach") {
            return;
        }
        let Expr::Call(keys_call) = unwrap_paren(member.obj.as_ref()) else {
            return;
        };
        let Callee::Expr(keys_callee) = &keys_call.callee else {
            return;
        };
        if !is_member_call(unwrap_paren(keys_callee.as_ref()), "Object", "keys") {
            return;
        }
        let Some(source_arg) = keys_call.args.first() else {
            return;
        };
        if source_arg.spread.is_some() {
            return;
        }
        let source_expr = unwrap_paren(source_arg.expr.as_ref());
        let spec = require_specifier(source_expr)
            .map(str::to_owned)
            .or_else(|| {
                let Expr::Ident(ident) = source_expr else {
                    return None;
                };
                state.aliases.get(ident.sym.as_str()).cloned()
            });
        let Some(spec) = spec else {
            return;
        };
        if !is_relative_reexport(&spec) {
            return;
        }
        let Some(callback_arg) = call.args.first() else {
            return;
        };
        if callback_arg.spread.is_some() {
            return;
        }
        let Some(key_name) = for_each_key_param(unwrap_paren(callback_arg.expr.as_ref())) else {
            return;
        };
        let found =
            match unwrap_paren(callback_arg.expr.as_ref()) {
                Expr::Fn(fn_expr) => fn_expr.function.body.as_ref().is_some_and(|body| {
                    body_exports_key(&body.stmts, &key_name, budget, depth + 1)
                }),
                Expr::Arrow(arrow) => match arrow.body.as_ref() {
                    ArrowFunctionBody::FunctionBody(body) => {
                        body_exports_key(&body.stmts, &key_name, budget, depth + 1)
                    }
                    ArrowFunctionBody::Expr(expr) => {
                        expr_exports_key(expr.as_ref(), &key_name, budget, depth + 1)
                    }
                },
                _ => false,
            };
        if found {
            note_reexport_spec(&spec, state);
        }
    }

    /// Returns the key parameter name of a plain `forEach` callback, or
    /// `None` when it is not a simple non-shadowing identifier parameter.
    fn for_each_key_param(expr: &Expr) -> Option<String> {
        fn param_names<'a>(params: impl Iterator<Item = &'a Pat>) -> Option<Vec<String>> {
            let mut names = Vec::new();
            for param in params {
                let Pat::Ident(ident) = param else {
                    return None;
                };
                names.push(ident.id.sym.to_string());
            }
            Some(names)
        }
        let names = match expr {
            Expr::Fn(fn_expr) => {
                if fn_expr.function.is_async || fn_expr.function.is_generator {
                    return None;
                }
                param_names(fn_expr.function.params.iter().map(|p| &p.pat))?
            }
            Expr::Arrow(arrow) => {
                if arrow.is_async || arrow.is_generator {
                    return None;
                }
                param_names(arrow.params.iter())?
            }
            _ => return None,
        };
        let (first, rest) = names.split_first()?;
        if rest
            .iter()
            .any(|name| matches!(name.as_str(), "exports" | "module" | "require"))
            || matches!(first.as_str(), "exports" | "module" | "require")
        {
            return None;
        }
        Some(first.clone())
    }

    fn body_exports_key(stmts: &[Stmt], key: &str, budget: &mut WalkBudget, depth: usize) -> bool {
        stmts
            .iter()
            .any(|stmt| stmt_exports_key(stmt, key, budget, depth))
    }

    fn stmt_exports_key(stmt: &Stmt, key: &str, budget: &mut WalkBudget, depth: usize) -> bool {
        if !budget.enter(depth) {
            return false;
        }
        match stmt {
            Stmt::Expr(expr_stmt) => {
                expr_exports_key(expr_stmt.expr.as_ref(), key, budget, depth + 1)
            }
            Stmt::Decl(Decl::Var(var)) => var.decls.iter().any(|decl| {
                decl.init
                    .as_ref()
                    .is_some_and(|init| expr_exports_key(init.as_ref(), key, budget, depth + 1))
            }),
            Stmt::Block(block) => body_exports_key(&block.stmts, key, budget, depth + 1),
            Stmt::If(if_stmt) => {
                stmt_exports_key(if_stmt.cons.as_ref(), key, budget, depth + 1)
                    || if_stmt
                        .alt
                        .as_ref()
                        .is_some_and(|alt| stmt_exports_key(alt.as_ref(), key, budget, depth + 1))
            }
            Stmt::Try(try_stmt) => {
                body_exports_key(&try_stmt.block.stmts, key, budget, depth + 1)
                    || try_stmt.handler.as_ref().is_some_and(|handler| {
                        body_exports_key(&handler.body.stmts, key, budget, depth + 1)
                    })
                    || try_stmt
                        .finalizer
                        .as_ref()
                        .is_some_and(|fin| body_exports_key(&fin.stmts, key, budget, depth + 1))
            }
            Stmt::Return(ret) => ret
                .arg
                .as_ref()
                .is_some_and(|arg| expr_exports_key(arg.as_ref(), key, budget, depth + 1)),
            Stmt::For(for_stmt) => stmt_exports_key(for_stmt.body.as_ref(), key, budget, depth + 1),
            Stmt::ForIn(for_stmt) => {
                stmt_exports_key(for_stmt.body.as_ref(), key, budget, depth + 1)
            }
            Stmt::ForOf(for_stmt) => {
                stmt_exports_key(for_stmt.body.as_ref(), key, budget, depth + 1)
            }
            Stmt::While(while_stmt) => {
                stmt_exports_key(while_stmt.body.as_ref(), key, budget, depth + 1)
            }
            Stmt::DoWhile(do_stmt) => {
                stmt_exports_key(do_stmt.body.as_ref(), key, budget, depth + 1)
            }
            _ => false,
        }
    }

    fn expr_exports_key(expr: &Expr, key: &str, budget: &mut WalkBudget, depth: usize) -> bool {
        if !budget.enter(depth) {
            return false;
        }
        match expr {
            Expr::Paren(paren) => expr_exports_key(paren.expr.as_ref(), key, budget, depth + 1),
            Expr::Call(call) => {
                if is_define_property_of_key(call, key) {
                    return true;
                }
                // Never descend into nested functions passed as arguments.
                call.args.iter().any(|arg| {
                    arg.spread.is_none()
                        && !matches!(
                            unwrap_paren(arg.expr.as_ref()),
                            Expr::Fn(_) | Expr::Arrow(_) | Expr::Class(_)
                        )
                        && expr_exports_key(arg.expr.as_ref(), key, budget, depth + 1)
                })
            }
            Expr::Assign(assign) => {
                if is_computed_key_assign(&assign.left, key) {
                    return true;
                }
                expr_exports_key(assign.right.as_ref(), key, budget, depth + 1)
            }
            Expr::Seq(seq) => seq
                .exprs
                .iter()
                .any(|item| expr_exports_key(item.as_ref(), key, budget, depth + 1)),
            Expr::Bin(bin) => {
                expr_exports_key(bin.left.as_ref(), key, budget, depth + 1)
                    || expr_exports_key(bin.right.as_ref(), key, budget, depth + 1)
            }
            Expr::Cond(cond) => {
                expr_exports_key(cond.cons.as_ref(), key, budget, depth + 1)
                    || expr_exports_key(cond.alt.as_ref(), key, budget, depth + 1)
            }
            Expr::Unary(unary) => expr_exports_key(unary.arg.as_ref(), key, budget, depth + 1),
            Expr::Await(await_expr) => {
                expr_exports_key(await_expr.arg.as_ref(), key, budget, depth + 1)
            }
            _ => false,
        }
    }

    fn is_define_property_of_key(call: &CallExpr, key: &str) -> bool {
        let Callee::Expr(callee) = &call.callee else {
            return false;
        };
        if !is_member_call(unwrap_paren(callee.as_ref()), "Object", "defineProperty") {
            return false;
        }
        let Some(target) = call.args.first() else {
            return false;
        };
        let Some(key_arg) = call.args.get(1) else {
            return false;
        };
        if target.spread.is_some() || key_arg.spread.is_some() {
            return false;
        }
        is_exports_target(target.expr.as_ref())
            && matches!(unwrap_paren(key_arg.expr.as_ref()), Expr::Ident(ident) if ident.sym.as_str() == key)
    }

    fn is_computed_key_assign(target: &AssignTarget, key: &str) -> bool {
        let Some(member) = assign_member(target) else {
            return false;
        };
        if !is_exports_target(member.obj.as_ref()) {
            return false;
        }
        match &member.prop {
            MemberProp::Computed(computed) => matches!(
                unwrap_paren(computed.expr.as_ref()),
                Expr::Ident(ident) if ident.sym.as_str() == key
            ),
            _ => false,
        }
    }

    /// Walks the entry module of a webpack UMD bundle.
    ///
    /// Shape (esprima 4):
    /// `(function (root, factory) { ...; module.exports = factory(); ... })
    /// (this, function () {
    ///   return (function (modules) { ...; return __webpack_require__(0); })
    ///     ([function (module, exports, __webpack_require__) {
    ///        exports.parseScript = ...; }, ...]);
    /// })`
    /// The wrapper must assign a factory-parameter call to
    /// `module.exports`, the factory must return a bootstrap call whose
    /// argument is the module-table array, and the entry index is the
    /// numeric literal of the bootstrap's `__webpack_require__(N)` call
    /// (defaulting to 0). Only that entry function's top-level body is
    /// walked, under the ordinary walk budgets.
    fn walk_webpack_entry(
        call: &CallExpr,
        state: &mut WalkState,
        budget: &mut WalkBudget,
        depth: usize,
    ) {
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        let Expr::Fn(wrapper) = unwrap_paren(callee.as_ref()) else {
            return;
        };
        // No arguments, or an async/generator wrapper, can never be the
        // synchronous webpack UMD entry shape — bail before any
        // parameter scan.
        if call.args.is_empty() || wrapper.function.is_async || wrapper.function.is_generator {
            return;
        }
        let Some(wrapper_body) = &wrapper.function.body else {
            return;
        };
        // Index only the parameters that can actually be supplied by
        // this call (`take(call.args.len())`), debiting one budget
        // tick per indexed parameter. A huge trailing parameter list
        // beyond the argument count costs nothing, and lookups in
        // `find_module_exports_factory` are O(1) instead of an O(P)
        // linear scan per candidate statement (no O(P x S) blowup).
        // Duplicate names keep their first index.
        let mut wrapper_params: HashMap<&str, usize> =
            HashMap::with_capacity(wrapper.function.params.len().min(call.args.len()).min(64));
        for (idx, param) in wrapper
            .function
            .params
            .iter()
            .take(call.args.len())
            .enumerate()
        {
            if !budget.tick() {
                return;
            }
            if let Pat::Ident(ident) = &param.pat {
                wrapper_params.entry(ident.id.sym.as_str()).or_insert(idx);
            }
        }
        let Some(factory_index) =
            find_module_exports_factory(&wrapper_body.stmts, &wrapper_params, budget, depth + 1)
        else {
            return;
        };
        let Some(factory_arg) = call.args.get(factory_index) else {
            return;
        };
        if factory_arg.spread.is_some() {
            return;
        }
        let Expr::Fn(factory) = unwrap_paren(factory_arg.expr.as_ref()) else {
            return;
        };
        let Some(factory_body) = &factory.function.body else {
            return;
        };
        let Some((bootstrap_body, elements)) =
            find_bootstrap_array(&factory_body.stmts, budget, depth + 1)
        else {
            return;
        };
        let entry_index = find_entry_require_index(bootstrap_body, budget, depth + 1).unwrap_or(0);
        let Some(elem) = elements.get(entry_index) else {
            return;
        };
        let Some(elem) = elem else {
            return;
        };
        if elem.spread.is_some() {
            return;
        }
        let Expr::Fn(entry_fn) = unwrap_paren(elem.expr.as_ref()) else {
            return;
        };
        // Webpack module signature: (module, exports, __webpack_require__).
        let signature_ok = entry_fn.function.params.len() >= 2
            && matches!(&entry_fn.function.params[1].pat, Pat::Ident(ident) if ident.id.sym.as_str() == "exports");
        if !signature_ok {
            return;
        }
        let Some(entry_body) = &entry_fn.function.body else {
            return;
        };
        walk_body(&entry_body.stmts, state, budget, depth + 1);
    }

    /// Finds `module.exports = <param>(...)` in a UMD wrapper body and
    /// returns the wrapper-parameter index of the invoked factory.
    /// `params` maps each supplied parameter name to its first index,
    /// so each candidate is an O(1) lookup.
    fn find_module_exports_factory(
        stmts: &[Stmt],
        params: &HashMap<&str, usize>,
        budget: &mut WalkBudget,
        depth: usize,
    ) -> Option<usize> {
        for stmt in stmts {
            if !budget.enter(depth) {
                return None;
            }
            match stmt {
                Stmt::Expr(expr_stmt) => {
                    if let Expr::Assign(assign) = unwrap_paren(expr_stmt.expr.as_ref())
                        && let Some(member) = assign_member(&assign.left)
                        && is_module_exports(member)
                        && let Expr::Call(inner) = unwrap_paren(assign.right.as_ref())
                        && let Callee::Expr(inner_callee) = &inner.callee
                        && let Expr::Ident(ident) = unwrap_paren(inner_callee.as_ref())
                        && let Some(idx) = params.get(ident.sym.as_str()).copied()
                    {
                        return Some(idx);
                    }
                }
                Stmt::Block(block) => {
                    if let Some(found) =
                        find_module_exports_factory(&block.stmts, params, budget, depth + 1)
                    {
                        return Some(found);
                    }
                }
                Stmt::If(if_stmt) => {
                    if let Some(found) = stmt_module_exports_factory(
                        if_stmt.cons.as_ref(),
                        params,
                        budget,
                        depth + 1,
                    ) {
                        return Some(found);
                    }
                    if let Some(alt) = &if_stmt.alt
                        && let Some(found) =
                            stmt_module_exports_factory(alt.as_ref(), params, budget, depth + 1)
                    {
                        return Some(found);
                    }
                }
                Stmt::Try(try_stmt) => {
                    if let Some(found) = find_module_exports_factory(
                        &try_stmt.block.stmts,
                        params,
                        budget,
                        depth + 1,
                    ) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn stmt_module_exports_factory(
        stmt: &Stmt,
        params: &HashMap<&str, usize>,
        budget: &mut WalkBudget,
        depth: usize,
    ) -> Option<usize> {
        find_module_exports_factory(std::slice::from_ref(stmt), params, budget, depth)
    }

    /// Finds the bootstrap call `return <fn>([module, ...])` (or the same
    /// call as an expression/variable initializer) in a factory body.
    /// Returns the bootstrap body statements and the module-table array
    /// literal.
    fn find_bootstrap_array<'a>(
        stmts: &'a [Stmt],
        budget: &mut WalkBudget,
        depth: usize,
    ) -> Option<(&'a [Stmt], &'a [Option<deno_ast::swc::ast::ExprOrSpread>])> {
        for stmt in stmts {
            if !budget.enter(depth) {
                return None;
            }
            let expr: &Expr = match stmt {
                Stmt::Return(ret) => ret.arg.as_ref()?.as_ref(),
                Stmt::Expr(expr_stmt) => expr_stmt.expr.as_ref(),
                Stmt::Decl(Decl::Var(var)) => {
                    let init = var.decls.first()?.init.as_ref()?;
                    init.as_ref()
                }
                Stmt::Block(block) => {
                    if let Some(found) = find_bootstrap_array(&block.stmts, budget, depth + 1) {
                        return Some(found);
                    }
                    continue;
                }
                _ => continue,
            };
            let Expr::Call(call) = unwrap_paren(expr) else {
                continue;
            };
            let Callee::Expr(callee) = &call.callee else {
                continue;
            };
            let Expr::Fn(bootstrap) = unwrap_paren(callee.as_ref()) else {
                continue;
            };
            let Some(first) = call.args.first() else {
                continue;
            };
            if first.spread.is_some() {
                continue;
            }
            let Expr::Array(array) = unwrap_paren(first.expr.as_ref()) else {
                continue;
            };
            let body = bootstrap.function.body.as_ref()?;
            return Some((&body.stmts, &array.elems));
        }
        None
    }

    /// Finds the numeric entry index of a `__webpack_require__(N)`-style
    /// call in the bootstrap body (statements only; nested functions and
    /// the module table are not entered).
    fn find_entry_require_index(
        stmts: &[Stmt],
        budget: &mut WalkBudget,
        depth: usize,
    ) -> Option<usize> {
        for stmt in stmts {
            if !budget.enter(depth) {
                return None;
            }
            match stmt {
                Stmt::Return(ret) => {
                    if let Some(arg) = &ret.arg
                        && let Some(found) = expr_entry_index(arg.as_ref(), budget, depth + 1)
                    {
                        return Some(found);
                    }
                }
                Stmt::Expr(expr_stmt) => {
                    if let Some(found) =
                        expr_entry_index(expr_stmt.expr.as_ref(), budget, depth + 1)
                    {
                        return Some(found);
                    }
                }
                Stmt::Decl(Decl::Var(var)) => {
                    for decl in &var.decls {
                        if let Some(init) = &decl.init
                            && let Some(found) = expr_entry_index(init.as_ref(), budget, depth + 1)
                        {
                            return Some(found);
                        }
                    }
                }
                Stmt::Block(block) => {
                    if let Some(found) = find_entry_require_index(&block.stmts, budget, depth + 1) {
                        return Some(found);
                    }
                }
                Stmt::If(if_stmt) => {
                    if let Some(found) = stmt_entry_index(if_stmt.cons.as_ref(), budget, depth + 1)
                    {
                        return Some(found);
                    }
                    if let Some(alt) = &if_stmt.alt
                        && let Some(found) = stmt_entry_index(alt.as_ref(), budget, depth + 1)
                    {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn stmt_entry_index(stmt: &Stmt, budget: &mut WalkBudget, depth: usize) -> Option<usize> {
        find_entry_require_index(std::slice::from_ref(stmt), budget, depth)
    }

    fn expr_entry_index(expr: &Expr, budget: &mut WalkBudget, depth: usize) -> Option<usize> {
        if !budget.enter(depth) {
            return None;
        }
        match unwrap_paren(expr) {
            Expr::Call(call) => {
                let Callee::Expr(callee) = &call.callee else {
                    return None;
                };
                let Expr::Ident(ident) = unwrap_paren(callee.as_ref()) else {
                    return None;
                };
                if !ident.sym.as_str().to_ascii_lowercase().contains("require") {
                    return None;
                }
                let first = call.args.first()?;
                if first.spread.is_some() {
                    return None;
                }
                let Expr::Lit(Lit::Num(num)) = unwrap_paren(first.expr.as_ref()) else {
                    return None;
                };
                if num.value.fract() == 0.0 && num.value >= 0.0 && num.value <= usize::MAX as f64 {
                    usize::try_from(num.value as u64).ok()
                } else {
                    None
                }
            }
            Expr::Seq(seq) => seq
                .exprs
                .iter()
                .find_map(|item| expr_entry_index(item.as_ref(), budget, depth + 1)),
            Expr::Assign(assign) => expr_entry_index(assign.right.as_ref(), budget, depth + 1),
            _ => None,
        }
    }

    fn collect_invoked_exports_params<'a>(
        stmts: &'a [Stmt],
        candidates: &BTreeSet<&'a str>,
        invoked: &mut BTreeSet<&'a str>,
        budget: &mut WalkBudget,
        depth: usize,
    ) {
        for stmt in stmts {
            if budget.exhausted() || invoked.len() == candidates.len() {
                return;
            }
            stmt_collect_invoked_exports(stmt, candidates, invoked, budget, depth);
        }
    }

    fn stmt_collect_invoked_exports<'a>(
        stmt: &'a Stmt,
        candidates: &BTreeSet<&'a str>,
        invoked: &mut BTreeSet<&'a str>,
        budget: &mut WalkBudget,
        depth: usize,
    ) {
        if !budget.enter(depth) || invoked.len() == candidates.len() {
            return;
        }
        match stmt {
            Stmt::Expr(expr) => {
                expr_collect_invoked_exports(
                    expr.expr.as_ref(),
                    candidates,
                    invoked,
                    budget,
                    depth + 1,
                );
            }
            Stmt::Block(block) => {
                collect_invoked_exports_params(
                    &block.stmts,
                    candidates,
                    invoked,
                    budget,
                    depth + 1,
                );
            }
            Stmt::If(stmt) => {
                expr_collect_invoked_exports(&stmt.test, candidates, invoked, budget, depth + 1);
                stmt_collect_invoked_exports(&stmt.cons, candidates, invoked, budget, depth + 1);
                if let Some(alt) = &stmt.alt {
                    stmt_collect_invoked_exports(alt, candidates, invoked, budget, depth + 1);
                }
            }
            Stmt::Try(stmt) => {
                collect_invoked_exports_params(
                    &stmt.block.stmts,
                    candidates,
                    invoked,
                    budget,
                    depth + 1,
                );
                if let Some(handler) = &stmt.handler {
                    collect_invoked_exports_params(
                        &handler.body.stmts,
                        candidates,
                        invoked,
                        budget,
                        depth + 1,
                    );
                }
                if let Some(finalizer) = &stmt.finalizer {
                    collect_invoked_exports_params(
                        &finalizer.stmts,
                        candidates,
                        invoked,
                        budget,
                        depth + 1,
                    );
                }
            }
            Stmt::Return(stmt) => {
                if let Some(arg) = &stmt.arg {
                    expr_collect_invoked_exports(arg, candidates, invoked, budget, depth + 1);
                }
            }
            Stmt::Decl(Decl::Var(var)) => {
                // UMD wrappers commonly invoke the factory into a variable:
                // `var v = factory(require, exports);` inside a branch.
                for declarator in &var.decls {
                    if budget.exhausted() || invoked.len() == candidates.len() {
                        return;
                    }
                    if let Some(init) = &declarator.init {
                        expr_collect_invoked_exports(
                            init.as_ref(),
                            candidates,
                            invoked,
                            budget,
                            depth + 1,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn expr_collect_invoked_exports<'a>(
        expr: &'a Expr,
        candidates: &BTreeSet<&'a str>,
        invoked: &mut BTreeSet<&'a str>,
        budget: &mut WalkBudget,
        depth: usize,
    ) {
        if !budget.enter(depth) || invoked.len() == candidates.len() {
            return;
        }
        match expr {
            Expr::Paren(paren) => {
                expr_collect_invoked_exports(&paren.expr, candidates, invoked, budget, depth + 1);
            }
            Expr::Call(call) => {
                if let Callee::Expr(callee) = &call.callee
                    && let Expr::Ident(ident) = unwrap_paren(callee.as_ref())
                {
                    let name = ident.sym.as_str();
                    if candidates.contains(name)
                        && call.args.iter().any(|arg| {
                            arg.spread.is_none()
                                && is_exports_producing(arg.expr.as_ref(), budget, depth + 1)
                        })
                    {
                        invoked.insert(name);
                    }
                }
                for arg in &call.args {
                    if budget.exhausted() || invoked.len() == candidates.len() {
                        return;
                    }
                    expr_collect_invoked_exports(
                        arg.expr.as_ref(),
                        candidates,
                        invoked,
                        budget,
                        depth + 1,
                    );
                }
            }
            Expr::Cond(cond) => {
                expr_collect_invoked_exports(&cond.test, candidates, invoked, budget, depth + 1);
                expr_collect_invoked_exports(&cond.cons, candidates, invoked, budget, depth + 1);
                expr_collect_invoked_exports(&cond.alt, candidates, invoked, budget, depth + 1);
            }
            Expr::Bin(bin) => {
                expr_collect_invoked_exports(&bin.left, candidates, invoked, budget, depth + 1);
                expr_collect_invoked_exports(&bin.right, candidates, invoked, budget, depth + 1);
            }
            Expr::Seq(seq) => {
                for item in &seq.exprs {
                    if budget.exhausted() || invoked.len() == candidates.len() {
                        return;
                    }
                    expr_collect_invoked_exports(item, candidates, invoked, budget, depth + 1);
                }
            }
            Expr::Unary(unary) => {
                expr_collect_invoked_exports(&unary.arg, candidates, invoked, budget, depth + 1);
            }
            Expr::Assign(assign) => {
                expr_collect_invoked_exports(&assign.right, candidates, invoked, budget, depth + 1);
            }
            _ => {}
        }
    }

    fn walk_body(stmts: &[Stmt], state: &mut WalkState, budget: &mut WalkBudget, depth: usize) {
        let mut inner = WalkState::default();
        for stmt in stmts {
            if budget.exhausted() {
                break;
            }
            collect_stmt(stmt, &mut inner, budget, depth);
        }
        let finished = inner.finish();
        state.names.extend(finished.names);
        for spec in finished.reexports {
            note_reexport_spec(&spec, state);
        }
    }

    fn fn_exports_body(expr: &Expr) -> Option<&[Stmt]> {
        let Expr::Fn(fn_expr) = unwrap_paren(expr) else {
            return None;
        };
        let has_exports = fn_expr.function.params.iter().any(
            |param| matches!(&param.pat, Pat::Ident(ident) if ident.id.sym.as_str() == "exports"),
        );
        if !has_exports {
            return None;
        }
        fn_expr
            .function
            .body
            .as_ref()
            .map(|body| body.stmts.as_slice())
    }

    fn exports_method_target<'a>(
        call: &'a CallExpr,
        object: &str,
        method: &str,
    ) -> Option<&'a deno_ast::swc::ast::ExprOrSpread> {
        let Callee::Expr(callee) = &call.callee else {
            return None;
        };
        if !is_member_call(unwrap_paren(callee.as_ref()), object, method) {
            return None;
        }
        call.args.first()
    }

    fn is_member_call(expr: &Expr, object: &str, method: &str) -> bool {
        let Expr::Member(member) = unwrap_paren(expr) else {
            return false;
        };
        is_ident(member.obj.as_ref(), object) && member_name(&member.prop) == Some(method)
    }

    fn helper_name(expr: &Expr) -> Option<&str> {
        match unwrap_paren(expr) {
            Expr::Ident(ident) => Some(ident.sym.as_str()),
            Expr::Member(member) => member_name(&member.prop),
            _ => None,
        }
    }

    fn note_require_reexport(expr: &Expr, state: &mut WalkState) {
        let spec = require_specifier(expr).map(str::to_owned).or_else(|| {
            let Expr::Ident(ident) = unwrap_paren(expr) else {
                return None;
            };
            state.aliases.get(ident.sym.as_str()).cloned()
        });
        let Some(spec) = spec else {
            return;
        };
        note_reexport_spec(&spec, state);
    }

    fn note_reexport_spec(spec: &str, state: &mut WalkState) {
        if is_relative_reexport(spec) && state.seen_reexports.insert(spec.to_owned()) {
            state.reexports.push(spec.to_owned());
        }
    }

    fn require_specifier(expr: &Expr) -> Option<&str> {
        let Expr::Call(call) = unwrap_paren(expr) else {
            return None;
        };
        let Callee::Expr(callee) = &call.callee else {
            return None;
        };
        if !is_ident(unwrap_paren(callee.as_ref()), "require") {
            return None;
        }
        let arg = call.args.first()?;
        if arg.spread.is_some() {
            return None;
        }
        let Expr::Lit(Lit::Str(text)) = unwrap_paren(arg.expr.as_ref()) else {
            return None;
        };
        text.value.as_str()
    }

    fn is_relative_reexport(spec: &str) -> bool {
        if spec.is_empty() || spec.contains('\0') || spec.contains('\\') || spec.contains("://") {
            return false;
        }
        spec.starts_with("./") || spec.starts_with("../")
    }

    fn is_exports_target(expr: &Expr) -> bool {
        is_exports_ident(expr) || is_module_exports_expr(expr)
    }

    /// Returns `true` when `expr` statically denotes the CJS `exports`
    /// object: literally `exports`/`module.exports`, or a call to a plain
    /// function whose body returns one of those on some branch. The
    /// latter is the `css-background-parser` UMD argument form
    /// `(function (exports) { ... })
    /// ((function (root) { if (CJS) return module.exports; ... })(this))`.
    fn is_exports_producing(expr: &Expr, budget: &mut WalkBudget, depth: usize) -> bool {
        if is_exports_target(expr) {
            return true;
        }
        if depth > MAX_WALK_DEPTH || !budget.tick() {
            return false;
        }
        let Expr::Call(call) = unwrap_paren(expr) else {
            return false;
        };
        let Callee::Expr(callee) = &call.callee else {
            return false;
        };
        match unwrap_paren(callee.as_ref()) {
            Expr::Fn(fn_expr) => fn_expr
                .function
                .body
                .as_ref()
                .is_some_and(|body| stmts_return_exports(&body.stmts, budget, depth + 1)),
            Expr::Arrow(arrow) => match arrow.body.as_ref() {
                ArrowFunctionBody::FunctionBody(body) => {
                    stmts_return_exports(&body.stmts, budget, depth + 1)
                }
                ArrowFunctionBody::Expr(body_expr) => is_exports_target(body_expr.as_ref()),
            },
            _ => false,
        }
    }

    fn stmts_return_exports(stmts: &[Stmt], budget: &mut WalkBudget, depth: usize) -> bool {
        stmts
            .iter()
            .any(|stmt| stmt_returns_exports(stmt, budget, depth))
    }

    fn stmt_returns_exports(stmt: &Stmt, budget: &mut WalkBudget, depth: usize) -> bool {
        if !budget.enter(depth) {
            return false;
        }
        match stmt {
            Stmt::Return(ret) => ret
                .arg
                .as_ref()
                .is_some_and(|arg| is_exports_target(arg.as_ref())),
            Stmt::Block(block) => stmts_return_exports(&block.stmts, budget, depth + 1),
            Stmt::If(if_stmt) => {
                stmt_returns_exports(if_stmt.cons.as_ref(), budget, depth + 1)
                    || if_stmt
                        .alt
                        .as_ref()
                        .is_some_and(|alt| stmt_returns_exports(alt.as_ref(), budget, depth + 1))
            }
            Stmt::Try(try_stmt) => {
                stmts_return_exports(&try_stmt.block.stmts, budget, depth + 1)
                    || try_stmt.handler.as_ref().is_some_and(|handler| {
                        stmts_return_exports(&handler.body.stmts, budget, depth + 1)
                    })
                    || try_stmt
                        .finalizer
                        .as_ref()
                        .is_some_and(|fin| stmts_return_exports(&fin.stmts, budget, depth + 1))
            }
            _ => false,
        }
    }

    fn binding_ident(pat: &Pat) -> Option<String> {
        match pat {
            Pat::Ident(ident) => Some(ident.id.sym.to_string()),
            _ => None,
        }
    }

    fn consider(names: &mut BTreeSet<String>, key: &str) {
        if is_facade_export_name(key) {
            names.insert(key.to_owned());
        }
    }

    fn unwrap_paren(expr: &Expr) -> &Expr {
        let mut current = expr;
        for _ in 0..super::MAX_CJS_EXPORT_CHAIN_OPS {
            let Expr::Paren(paren) = current else {
                break;
            };
            current = paren.expr.as_ref();
        }
        current
    }
}

#[cfg(feature = "cjs-exports")]
pub use lex::{
    CJS_REEXPORT_MAX_DEPTH, CJS_REEXPORT_MAX_FILES, CjsExportScan, MAX_REEXPORT_ATTEMPTS,
    MAX_REEXPORT_TOTAL_BYTES, extract_cjs_named_exports, looks_like_esm_syntax,
    named_exports_following, named_exports_following_resolved, scan_cjs_exports,
};

#[cfg(test)]
mod tests {
    // Critical parser lookahead: test token boundaries and the failure-cache invariant directly.
    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_type_args_lookahead_boundaries_and_limits() {
        for source in [
            "<A, B>()",
            "<(x: number) => void, B>()",
            "<(x: number) => <T>(y: T) => R, B>()",
            "<Box<A>, { x: [B, C] }>()",
            "<'é>💡', \"\\\">\", `é>${Box<`x${T}`>}`>()",
            "<A /* > */ , B>()",
            "<A // >\n, B>()",
            "<A // >\r, B>()",
            "<A // >\u{2028}, B>()",
            "<A // >\u{2029}, B>()",
            "<A> // é >\u{2028}identifier",
            "<A> // é >\u{2029}identifier",
            "<A> // >\nidentifier",
            "<A> // >\ridentifier",
        ] {
            let mut cache = HashMap::new();
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut cache),
                Ok(true),
                "{source}"
            );
            assert_eq!(cache.get(&0), Some(&true));
        }
        for suffix in [
            "", "(", "`", ".", ",", ")", "]", "}", ";", "?", ":", "=", ">", "|", "&", "/", "*",
            "+", "-", "%", "^", "!", "<", "\n", "\r", "\u{2028}", "\u{2029}",
        ] {
            let source = format!("<A> \t/* é > */{suffix}");
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut HashMap::new()),
                Ok(true),
                "{source}"
            );
        }
        for suffix in ["identifier", "9", "'str'", "\"str\"", "é"] {
            let source = format!("<A> /* comment */ {suffix}");
            let mut cache = HashMap::new();
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut cache),
                Ok(false),
                "{source}"
            );
            assert_eq!(cache.get(&0), Some(&false));
        }
        for source in [
            "<A",
            "<A /* >",
            "<'é\\",
            "<`é${T}",
            "<A)",
            "<(A>",
            "<(x: number) => R",
        ] {
            let mut cache = HashMap::new();
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut cache),
                Ok(false),
                "{source}"
            );
            assert_eq!(cache.get(&0), Some(&false));
        }
        let source = format!("<{}T{}>", "Box<".repeat(256), ">".repeat(256));
        let mut cache = HashMap::new();
        assert_eq!(
            super::looks_like_ts_type_args(source.as_bytes(), 1, &mut cache),
            Err(())
        );
        assert!(cache.is_empty());
        assert!(!super::structural_parse_within_limits(
            &format!("const x = pick{source}();"),
            256,
            true,
            false
        ));
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_type_args_cache_is_exact_and_keeps_completed_inner_candidates() {
        for source in ["<pick<A, B>()", "<pick<A, B>())", "<pick<A, B>();"] {
            let mut cache = HashMap::new();
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut cache),
                Ok(false)
            );
            assert_eq!(cache.len(), 2, "{source}");
            assert_eq!(cache.get(&0), Some(&false), "{source}");
            assert_eq!(cache.get(&5), Some(&true), "{source}");
        }
        for source in ["<A<B)", "<A<B]", "<A<B}", "<A<B;", "<A<B", "<A<B return"] {
            let mut cache = HashMap::new();
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut cache),
                Ok(false),
                "{source}"
            );
            assert_eq!(cache.len(), 2, "{source}");
            assert!(cache.values().all(|&value| !value), "{source}");
        }
        let source = "<A; pick<B, C>()";
        let mut cache = HashMap::new();
        assert_eq!(
            super::looks_like_ts_type_args(source.as_bytes(), 1, &mut cache),
            Ok(false)
        );
        assert_eq!(cache, HashMap::from([(0, false)]));
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_type_args_operators_and_follower_trivia() {
        for args in [
            "-1, B",
            "+1, B",
            "A | -1, B",
            "A & -1, B",
            "A extends B ? -1 : +1",
            "() => -1",
            "1e-3, 1e+3",
            "{ a: number; b: string }, B",
            "[A, B], (A | B)",
            "typeof A, keyof B, readonly C[], infer D, unique symbol",
            "new () => void, never, unknown, any, null, true, false",
            "as, satisfies",
        ] {
            let source = format!("<{args}>()");
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut HashMap::new()),
                Ok(true),
                "{source}"
            );
        }
        for op in [
            "+", "-", "*", "/", "%", "^", "~", "!", "=", "==", "===", "!=", "!==", "&&", "||",
            "??", "<=", "<<",
        ] {
            let source = format!("<A {op} B, C>()");
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut HashMap::new()),
                Ok(false),
                "{source}"
            );
        }
        for keyword in [
            "await", "return", "yield", "throw", "if", "else", "for", "while", "do", "switch",
            "case", "break", "continue", "try", "catch", "finally", "let", "const", "var",
            "function", "class", "debugger", "with",
        ] {
            let source = format!("<A {keyword} B>()");
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut HashMap::new()),
                Ok(false),
                "{source}"
            );
        }
        for space in [
            ' ', '\t', '\u{b}', '\u{c}', '\u{a0}', '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}',
            '\u{2003}', '\u{2004}', '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}',
            '\u{200a}', '\u{202f}', '\u{205f}', '\u{3000}', '\u{feff}',
        ] {
            let source = format!("<A, B>{space}/* comment */{space}()");
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), 1, &mut HashMap::new()),
                Ok(true),
                "{source:?}"
            );
        }
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_type_args_qualified_property_line_terminator_regressions() {
        for terminator in ["\n", "\r", "\u{2028}", "\u{2029}"] {
            let source = format!("pick<typeof obj.{terminator} return, B>()");
            let opening = source.find('<').unwrap();
            let mut cache = HashMap::new();
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), opening + 1, &mut cache),
                Ok(true),
                "{source:?}"
            );
            assert_eq!(cache.get(&opening), Some(&true), "{source:?}");
        }
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_type_args_qualified_property_line_terminator_arrow_scope_regressions() {
        for terminator in ["\n", "\r", "\u{2028}", "\u{2029}"] {
            let source = format!(
                "const f = async () => pick<typeof obj.{terminator} return, B>() ? await /\\)/ : 0;"
            );
            assert!(
                super::structural_parse_within_limits(&source, 256, true, false),
                "{source:?}"
            );
        }
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_type_args_pass11_helper_regressions() {
        for (source, expected) in [
            ("pick<typeof obj.return, B>()", true),
            ("pick<typeof obj.instanceof, B>()", true),
            ("pick<typeof obj. /* trivia */ return, B>()", true),
            ("pick<typeof obj.delete, B>()", true),
            ("pick<typeof obj.in, B>()", true),
            ("pick<0x1f, -0xe, 1e-3, 1e+3>()", true),
            ("pick<0X1F, 0b101, 0B101, 0o17, 0O17, 1_000n>()", true),
            ("pick<{ [K in keyof T]: T[K] }, B>()", true),
            ("a < b instanceof C, c > (d)", false),
            ("a < delete b, c > (d)", false),
            ("a < b in C, c > (d)", false),
            ("a < 0xe+1, c > (d)", false),
            ("<0xe+1, c>()", false),
            ("<0XE-1, c>()", false),
            ("<...return, B>()", false),
        ] {
            let opening = source.find('<').unwrap();
            let mut cache = HashMap::new();
            assert_eq!(
                super::looks_like_ts_type_args(source.as_bytes(), opening + 1, &mut cache),
                Ok(expected),
                "{source}"
            );
            assert_eq!(cache.get(&opening), Some(&expected), "{source}");
        }
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_type_args_pass11_arrow_scope_regressions() {
        for source in [
            r"const f = async () => pick<typeof obj.return, B>() ? await /\)/ : 0;",
            r"const f = async () => pick<typeof obj.instanceof, B>() ? await /\)/ : 0;",
            r"const f = async () => pick<typeof obj.delete, B>() ? await /\)/ : 0;",
            r"const f = async () => pick<typeof obj.in, B>() ? await /\)/ : 0;",
            r"const f = async () => pick<0x1f, -0xe, 1e-3, 1e+3>() ? await /\)/ : 0;",
            r"async function f(a, b, c, d) { return (() => a < b instanceof C, await /\)/, c > (d)); }",
            r"async function f(a, b, c, d) { return (() => a < b in c, await /\)/, c > (d)); }",
            r"async function f(a, b, c, d) { return (() => a < delete b, await /\)/, c > (d)); }",
            r"async function f(a, c, d) { return (() => a < 0xe+1, await /\)/, c > (d)); }",
        ] {
            assert!(
                super::structural_parse_within_limits(source, 256, true, false),
                "{source}"
            );
        }
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_generic_pass9_regressions() {
        for source in [
            r"a < b; const f = async () => pick<A, B>() ? await /\)/ : 0;",
            r"const x = a < pick<A, B>();",
            r"const g = async () => (a < pick<A, B>(), await /\)/);",
            r"async function f(a, b, c, d) { return (() => a < b + 1, c > (d), await /\)/); }",
            r"async function f(a, b, c, d) { return (() => a < b + 1, await /\)/, c > (d)); }",
            r"const f = async () => pick<-1, B>() ? await /\)/ : 0;",
            r"const f = async () => pick<A | -1, B>() ? await /\)/ : 0;",
            "const f = async () => pick<A, B>\x0c() ? await /\\)/ : 0;",
        ] {
            assert!(
                super::structural_parse_within_limits(source, 256, true, false),
                "{source}"
            );
        }
        let flat = (0..260)
            .map(|i| format!("a{i} < b{i};"))
            .collect::<String>();
        assert!(super::structural_parse_within_limits(
            &flat, 256, true, true
        ));
        assert!(crate::esm_static::scan_esm_static("flat.ts", &flat).is_ok());

        let division = format!("a < b; const x = Foo<Bar> / {}x / y;", "!".repeat(400));
        for is_module in [false, true] {
            assert!(!super::structural_parse_within_limits(
                &division, 256, true, is_module
            ));
        }
        let err = crate::esm_static::scan_esm_static("division.ts", &division).unwrap_err();
        assert!(err.contains("nesting or chain limit"), "{err}");

        let nested = format!("pick{}T{}();", "<".repeat(257), ">".repeat(257));
        assert!(!super::structural_parse_within_limits(
            &nested, 256, true, true
        ));
        let err = crate::esm_static::scan_esm_static("nested.ts", &nested).unwrap_err();
        assert!(err.contains("nesting or chain limit"), "{err}");
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn relational_comma_ends_arrow_scope() {
        for source in [
            r"async function f(a, b) { return (() => a < b, await /\)/); }",
            r"async function f(a, b, c, d) { return (() => a < b, c > d, await /\)/); }",
        ] {
            for is_ts in [false, true] {
                assert!(
                    super::structural_parse_within_limits(source, 256, is_ts, false),
                    "{source}, is_ts={is_ts}"
                );
            }
            assert_eq!(
                super::extract_cjs_named_exports(&format!("{source}\nexports.ok = 1;")),
                vec!["ok"]
            );
        }
        let source = r"const f = async () => pick<(x: number) => void, B>() ? await /\)/ : 0;";
        assert!(super::structural_parse_within_limits(
            source, 256, true, false
        ));
    }
    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_assertion_comparison_regex() {
        for ty in ["-1", "Foo"] {
            let source = format!(r"const ok = y as {ty} > /\)/.source.length;");
            assert!(
                super::structural_parse_within_limits(&source, 256, true, false),
                "{ty}"
            );
        }
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn ts_type_argument_comma_preserves_arrow_scope() {
        let source = r"const f = async () => pick<A, B>() ? await /\)/ : 0;";
        assert!(super::structural_parse_within_limits(
            source, 256, true, false
        ));
        let sibling = format!(
            "const await = 8; const f = (async () => 1, await / {}1 / 2);",
            "!".repeat(400)
        );
        assert!(!super::structural_parse_within_limits(
            &sibling, 256, true, false
        ));
    }
    use super::*;

    #[test]
    fn strips_one_bom_and_one_shebang_line() {
        assert_eq!(
            strip_bom_and_shebang("\u{feff}#!/usr/bin/env node\nexports.x = 1;\n"),
            "exports.x = 1;\n"
        );
        assert_eq!(
            strip_bom_and_shebang("#!/usr/bin/env node\r\nexports.x = 1;\n"),
            "exports.x = 1;\n"
        );
        assert_eq!(
            strip_bom_and_shebang("#!/usr/bin/env node\rexports.x = 1;\n"),
            "exports.x = 1;\n"
        );
        assert_eq!(
            strip_bom_and_shebang("#!/usr/bin/env node\u{2028}exports.x = 1;\n"),
            "exports.x = 1;\n"
        );
        assert_eq!(
            strip_bom_and_shebang("#!/usr/bin/env node\u{2029}exports.x = 1;\n"),
            "exports.x = 1;\n"
        );
        assert_eq!(
            strip_bom_and_shebang("exports.x = 1;\n"),
            "exports.x = 1;\n"
        );
        assert_eq!(strip_bom_and_shebang("#!/bin/sh"), "");
    }

    #[test]
    fn facade_escapes_url_and_skips_unsafe_names() {
        let rendered = render_cjs_facade(
            "npm://registry.npmjs.org/pkg/1.0.0/0/a\"b\\c\n\u{2028}",
            &[
                "add".to_owned(),
                "add".to_owned(),
                "default".to_owned(),
                "__vael_cjs_exports".to_owned(),
                "__vael_read_cjs_export".to_owned(),
                "__vael_require_npm".to_owned(),
                "class".to_owned(),
                "foo-bar".to_owned(),
                "123bad".to_owned(),
                "chunk".to_owned(),
                "undefined".to_owned(),
                "requireNpm".to_owned(),
            ],
        );
        assert!(rendered.starts_with(
            "import { requireNpm as __vael_require_npm } from \"vael-npm-cjs:runtime\";\n"
        ));
        assert!(rendered.contains(
            "__vael_require_npm(\"npm://registry.npmjs.org/pkg/1.0.0/0/a\\\"b\\\\c\\n\\u2028\")"
        ));
        assert!(rendered.contains("export default __vael_cjs_exports;\n"));
        assert!(rendered.contains("function __vael_read_cjs_export(mod, key)"));
        assert!(rendered.contains("void 0"));
        assert!(!rendered.contains("return undefined"));
        assert!(rendered.contains("__vael_gopd(cur, key)"));
        assert!(rendered.contains("export { __vael_e0 as add };\n"));
        assert!(rendered.contains("export { __vael_e1 as chunk };\n"));
        assert!(rendered.contains("export { __vael_e2 as undefined };\n"));
        assert!(rendered.contains("export { __vael_e3 as requireNpm };\n"));
        assert!(!rendered.contains(" as default };"));
        assert!(!rendered.contains(" as class };"));
        assert!(!rendered.contains(" as __vael_cjs_exports };"));
        assert!(!rendered.contains(" as __vael_read_cjs_export };"));
        assert!(!rendered.contains(" as __vael_require_npm };"));
        assert!(!rendered.contains("export const "));
        assert!(!rendered.contains("foo-bar"));
        assert!(!rendered.contains("123bad"));
        assert_eq!(rendered.matches(" as add };").count(), 1);

        // Both export orders for `native`, `undefined`, `requireNpm`, `znative` emit valid
        // collision-free alias exports with `void 0` and own-or-proto descriptor lookup.
        for order in [
            ["native", "undefined", "requireNpm", "znative"],
            ["znative", "requireNpm", "undefined", "native"],
        ] {
            let names: Vec<String> = order.iter().map(|s| (*s).to_owned()).collect();
            let out = render_cjs_facade("npm://host/pkg/1.0.0/0/index.js", &names);
            assert!(out.contains("import { requireNpm as __vael_require_npm }"));
            assert!(!out.contains("undefined;"));
            assert!(!out.contains("export const "));
            for (idx, name) in order.iter().enumerate() {
                assert!(
                    out.contains(&format!(
                        "const __vael_e{idx} = __vael_read_cjs_export(__vael_cjs_exports, \"{name}\");\nexport {{ __vael_e{idx} as {name} }};\n"
                    )),
                    "order {order:?} missing alias for {name}:\n{out}"
                );
            }
        }
    }

    #[test]
    fn json_facade_escapes_quote_and_backslash() {
        let rendered = render_json_facade("npm://host/pkg/1.0.0/0/data\".json");
        assert!(rendered.contains("import { requireNpmJson } from \"vael-npm-cjs:runtime\";\n"));
        assert!(rendered.contains("requireNpmJson(\"npm://host/pkg/1.0.0/0/data\\\".json\")"));
        assert!(rendered.contains("export default __vael_json_export;\n"));
        assert!(!rendered.contains("export const"));
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_ignores_comments_strings_and_nested_functions() {
        let source = r#"
            // exports.commented = 1;
            const text = "exports.string = 1";
            exports.visible = 1;
            exports["also"] = 2;
            module.exports.other = 3;
            module.exports["quoted"] = 4;
            function hidden() { exports.nestedFn = 1; }
            exports.outer = function () { exports.inner = 1; };
            (function () { exports.iife = 1; })();
        "#;
        // The parameterless immediately-invoked function at the end does
        // execute against the enclosing `exports`, so `iife` is a genuine
        // export site; the merely-declared and merely-assigned nested
        // functions above are not entered.
        assert_eq!(
            extract_cjs_named_exports(source),
            vec![
                "also".to_owned(),
                "iife".to_owned(),
                "other".to_owned(),
                "outer".to_owned(),
                "quoted".to_owned(),
                "visible".to_owned(),
            ]
        );
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_object_assign_define_property_and_filters() {
        let source = concat!(
            "\u{feff}#!/usr/bin/env node\n",
            "module.exports = { add, \"sub\": 1, ...rest, [computed]: 2, default: 0, \"not-valid\": 1, get count() { return 1; } };\n",
            "Object.defineProperty(exports, \"chunk\", { value: 1 });\n",
            "Object.defineProperty(module.exports, \"pad\", { value: 2 });\n",
            "Object.defineProperty(exports, \"foo-bar\", { value: 3 });\n",
            "exports.default = 1;\n",
            "exports.class = 1;\n",
            "exports.__vael_cjs_exports = 1;\n",
            "exports.let = 1;\n",
        );
        assert_eq!(
            extract_cjs_named_exports(source),
            vec![
                "add".to_owned(),
                "chunk".to_owned(),
                "count".to_owned(),
                "pad".to_owned(),
                "sub".to_owned()
            ]
        );
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_parse_error_returns_empty() {
        assert!(extract_cjs_named_exports("exports.foo = ;").is_empty());
        assert!(extract_cjs_named_exports("").is_empty());
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn looks_like_esm_syntax_requires_a_top_level_module_decl() {
        assert!(looks_like_esm_syntax("export const x = 1;\n"));
        assert!(looks_like_esm_syntax("import foo from \"foo\";\n"));
        assert!(looks_like_esm_syntax("export { a };\nexport default 1;\n"));
        assert!(looks_like_esm_syntax("export * from \"./x.js\";\n"));
        assert!(!looks_like_esm_syntax("module.exports = {};\n"));
        assert!(!looks_like_esm_syntax("const x = \"export default 1\";\n"));
        assert!(!looks_like_esm_syntax(
            "// export const x = 1;\nexports.x = 1;\n"
        ));
        assert!(!looks_like_esm_syntax("export const =\n"));
        assert!(!looks_like_esm_syntax(
            "\u{feff}#!/usr/bin/env node\nmodule.exports = 1;\n"
        ));
        assert!(looks_like_esm_syntax(
            "\u{feff}#!/usr/bin/env node\nexport const cli = 1;\n"
        ));
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_drops_eval_and_arguments() {
        let names =
            extract_cjs_named_exports("exports.eval = 1; exports.arguments = 2; exports.ok = 3;\n");
        assert_eq!(names, vec!["ok".to_owned()]);
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_typescript_export_star_records_relative_reexports() {
        let source = r#"
            "use strict";
            var __exportStar = function (m, exports) {};
            __exportStar(require("./types"), exports);
            var parse_1 = require("./parse");
            __exportStar(parse_1, exports);
            __export(require("../sibling.js"));
            __export(require("bare-pkg"));
            __export(require("/etc/passwd"));
        "#;
        let scan = scan_cjs_exports(source);
        assert_eq!(
            scan.reexports,
            vec![
                "./types".to_owned(),
                "./parse".to_owned(),
                "../sibling.js".to_owned(),
            ]
        );
        assert!(scan.names.is_empty());
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_esbuild_export_helper_and_define_properties() {
        let source = r#"
            var __export = (target, all) => {
                for (var name in all) Object.defineProperty(target, name, { get: all[name] });
            };
            __export(exports, {
                assert: () => assert,
                "create": () => create,
                default: () => def,
            });
            Object.defineProperties(module.exports, {
                md5: { enumerable: true, get: function () { return md5; } },
                sha1: { value: 1 },
            });
            Object.assign(exports, require("./extra.js"), { pad: 1 });
        "#;
        let scan = scan_cjs_exports(source);
        assert_eq!(
            scan.names,
            vec![
                "assert".to_owned(),
                "create".to_owned(),
                "md5".to_owned(),
                "pad".to_owned(),
                "sha1".to_owned(),
            ]
        );
        assert_eq!(scan.reexports, vec!["./extra.js".to_owned()]);
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_umd_factory_exports_parameter() {
        let source = r#"
            (function (global, factory) {
                typeof exports === "object" && typeof module !== "undefined" ? factory(exports) :
                typeof define === "function" && define.amd ? define(["exports"], factory) :
                (factory(global.hashwasm = {}));
            })(this, (function (exports) {
                "use strict";
                function hidden() { exports.nested = 1; }
                exports.md5 = function () { exports.inner = 1; };
                exports.sha256 = sha256;
                module.exports.assert = assert;
            }));
        "#;
        assert_eq!(
            extract_cjs_named_exports(source),
            vec!["assert".to_owned(), "md5".to_owned(), "sha256".to_owned()]
        );
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_exported_bag_self_properties_and_iife_and_umd_var_factory() {
        // `events`-style: the exported value's own static properties are
        // named exports; its prototype's are not, and neither are a plain
        // local object's.
        let events = r#"
            function EventEmitter() {}
            module.exports = EventEmitter;
            module.exports.once = once;
            EventEmitter.EventEmitter = EventEmitter;
            EventEmitter.listenerCount = listenerCount;
            EventEmitter.prototype.emit = emit;
            Object.defineProperty(EventEmitter, "defaultMaxListeners", { enumerable: true });
            var local = {};
            local.notExported = 1;
        "#;
        assert_eq!(
            extract_cjs_named_exports(events),
            vec![
                "EventEmitter".to_owned(),
                "defaultMaxListeners".to_owned(),
                "listenerCount".to_owned(),
                "once".to_owned(),
            ]
        );

        // `escodegen`-style whole-file parameterless IIFE.
        let iife = r#"
            (function () {
                "use strict";
                function hidden() { exports.nested = 1; }
                exports.generate = generate;
                exports.version = version;
            }());
            function declared() { exports.declared = 1; }
        "#;
        assert_eq!(
            extract_cjs_named_exports(iife),
            vec!["generate".to_owned(), "version".to_owned()]
        );

        // An IIFE whose `exports` parameter is shadowed by a non-exports
        // argument is not an export site.
        let shadowed = "(function (exports) { exports.nope = 1; })({});\n";
        assert!(extract_cjs_named_exports(shadowed).is_empty());

        // `jsonc-parser`-style UMD: the factory is invoked into a variable
        // inside a conditional branch, with `exports` as a later argument.
        let umd = r#"
            (function (factory) {
                if (typeof module === "object" && typeof module.exports === "object") {
                    var v = factory(require, exports);
                    if (v !== undefined) module.exports = v;
                } else if (typeof define === "function" && define.amd) {
                    define(["require", "exports"], factory);
                }
            })(function (require, exports) {
                Object.defineProperty(exports, "__esModule", { value: true });
                exports.applyEdits = exports.modify = void 0;
                exports.modify = modify;
                exports.applyEdits = applyEdits;
            });
        "#;
        assert_eq!(
            extract_cjs_named_exports(umd),
            vec![
                "__esModule".to_owned(),
                "applyEdits".to_owned(),
                "modify".to_owned()
            ]
        );
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn keys_for_each_barrel_follows_relative_child_names() {
        // `@babel/types`-style barrel in the root and in an intermediate
        // module: names must chain through both `Object.keys` copies.
        let root = r#"
            "use strict";
            Object.defineProperty(exports, "__esModule", { value: true });
            exports.rootName = 1;
            var _generated = require("./builders/generated/index.js");
            Object.keys(_generated).forEach(function (key) {
              if (key === "default" || key === "__esModule") return;
              if (Object.prototype.hasOwnProperty.call(_exportNames, key)) return;
              Object.defineProperty(exports, key, {
                enumerable: true,
                get: function () { return _generated[key]; }
              });
            });
            var _direct = require("./direct.js");
            Object.keys(_direct).forEach(function (key) {
              exports[key] = _direct[key];
            });
        "#;
        let generated = r#"
            var _lowercase = require("./lowercase.js");
            Object.keys(_lowercase).forEach(function (key) {
              if (key === "default") return;
              Object.defineProperty(exports, key, { enumerable: true, get: function () { return _lowercase[key]; } });
            });
        "#;
        let lowercase = "exports.classProperty = classProperty;\nexports.arrayExpression = f;\n";
        let direct = "exports.directName = 1;\n";

        let scan = scan_cjs_exports(root);
        assert_eq!(
            scan.reexports,
            vec![
                "./builders/generated/index.js".to_owned(),
                "./direct.js".to_owned()
            ]
        );

        let files = [
            ("root.js", root),
            ("./builders/generated/index.js", generated),
            ("./lowercase.js", lowercase),
            ("./direct.js", direct),
        ];
        let names = named_exports_following("root.js", root, |_parent, spec| {
            files
                .iter()
                .find(|(key, _)| *key == spec)
                .map(|(key, src)| ((*key).to_owned(), (*src).to_owned()))
        });
        assert_eq!(
            names,
            vec![
                "__esModule".to_owned(),
                "arrayExpression".to_owned(),
                "classProperty".to_owned(),
                "directName".to_owned(),
                "rootName".to_owned(),
            ]
        );

        // Negatives: an unaliased source, a callback exporting some other
        // identifier, and a bare (non-relative) child are not followed.
        let negatives = [
            "Object.keys(someObj).forEach(function (key) { Object.defineProperty(exports, key, {}); });\n",
            "var c = require('./c.js');\nObject.keys(c).forEach(function (key) { Object.defineProperty(exports, other, {}); });\n",
            "var c = require('bare-pkg');\nObject.keys(c).forEach(function (key) { exports[key] = c[key]; });\n",
            "var c = require('./c.js');\nObject.keys(c).forEach(function (exports) { Object.defineProperty(exports, exports, {}); });\n",
        ];
        for source in negatives {
            assert!(
                scan_cjs_exports(source).reexports.is_empty(),
                "expected no re-export for `{source}`"
            );
        }
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_umd_exports_producing_arg_webpack_entry_and_define_getter() {
        // `css-background-parser` style: the exports argument is produced
        // by an IIFE that returns `module.exports` on its CJS branch.
        let css_bg = r#"
            (function (exports) {
                exports.BackgroundList = BackgroundList;
                exports.parseElementStyle = function (styleObject) { return styleObject; };
            })((function (root) {
                if (typeof module !== 'undefined' && module.exports !== undefined) return module.exports;
                return (root.cssBgParser = {});
            })(this));
        "#;
        assert_eq!(
            extract_cjs_named_exports(css_bg),
            vec!["BackgroundList".to_owned(), "parseElementStyle".to_owned()]
        );

        // `esprima` style webpack UMD bundle: only the entry module's
        // exports are bundle exports.
        let webpack = r#"
            (function webpackUniversalModuleDefinition(root, factory) {
                if (typeof exports === 'object' && typeof module === 'object')
                    module.exports = factory();
                else
                    root["esprima"] = factory();
            })(this, function () {
                return (function (modules) {
                    function __webpack_require__(moduleId) { return modules[moduleId].exports; }
                    return __webpack_require__(0);
                })([
                    function (module, exports, __webpack_require__) {
                        "use strict";
                        exports.parse = parse;
                        exports.parseScript = parseScript;
                    },
                    function (module, exports, __webpack_require__) {
                        exports.internalOnly = 1;
                    }
                ]);
            });
        "#;
        assert_eq!(
            extract_cjs_named_exports(webpack),
            vec!["parse".to_owned(), "parseScript".to_owned()]
        );

        // `jju` style lazy getters on `module.exports`.
        let getters = r#"
            module.exports.__defineGetter__('parse', function () { return require('./lib/parse').parse; });
            module.exports.__defineGetter__('stringify', function () { return require('./lib/stringify').stringify; });
            exports.__defineSetter__('tokenize', function (v) {});
        "#;
        assert_eq!(
            extract_cjs_named_exports(getters),
            vec![
                "parse".to_owned(),
                "stringify".to_owned(),
                "tokenize".to_owned()
            ]
        );
    }

    // Destructured local bindings that shadow the CJS free variables
    // must suppress the whole IIFE body (the assignments target the
    // local, not the enclosing `exports`/`module`).
    #[cfg(feature = "cjs-exports")]
    #[test]
    fn iife_destructuring_shadow_detection() {
        for source in [
            // Object destructuring of `exports`.
            "(function () { const { exports } = local; exports.fake = 1; }());\n",
            "(function () { let { x: exports } = local; exports.fake = 1; }());\n",
            // Nested object destructuring.
            "(function () { var { a: { exports } } = local; exports.fake = 1; }());\n",
            // Array destructuring of `module`.
            "(function () { const [module] = xs; module.exports = { fake: 1 }; exports.fake = 1; }());\n",
            // Assignment-pattern default binding `module`.
            "(function () { let [module = {}] = xs; exports.fake = 1; }());\n",
            // Rest binding of `require` (object rest) and array rest.
            "(function () { const { foo, ...require } = local; exports.fake = 1; }());\n",
            "(function () { const [...require] = xs; exports.fake = 1; }());\n",
            // Object assignment-pattern property `{ exports = {} }`.
            "(function () { const { exports = {} } = local; exports.fake = 1; }());\n",
            // Arrow IIFE with a destructured local.
            "(() => { const { exports } = local; exports.fake = 1; })();\n",
            // Destructured parameters binding CJS names.
            "(function ({ exports }) { exports.fake = 1; })({});\n",
            "(function ([module]) { exports.fake = 1; })([]);\n",
            "(({ require }) => { exports.fake = 1; })({});\n",
        ] {
            assert!(
                extract_cjs_named_exports(source).is_empty(),
                "expected no exports for shadowed IIFE `{source}`"
            );
        }
        // Positive controls: destructuring unrelated names does not
        // shadow, and the enclosing `exports` assignments are real.
        for source in [
            "(function () { const { foo } = local; exports.real = 1; }());\n",
            // Renaming `{exports: e}` binds `e`, not `exports`.
            "(function () { let { exports: e } = local; exports.real = 1; }());\n",
            "(function () { const [a, b] = xs; exports.real = 1; }());\n",
            "(function ({ foo }) { exports.real = 1; })({});\n",
            "(() => { const { foo } = local; exports.real = 1; })();\n",
        ] {
            assert_eq!(
                extract_cjs_named_exports(source),
                vec!["real".to_owned()],
                "expected `real` export for `{source}`"
            );
        }
    }

    // Hoisted `var` declarations nested in blocks/branches/loops
    // shadow the enclosing `exports` for the whole IIFE body, while
    // a `var` inside a nested function stays local to that function.
    #[cfg(feature = "cjs-exports")]
    #[test]
    fn iife_nested_hoisted_var_shadowing_detection() {
        assert!(
            extract_cjs_named_exports(
                "(function () { if (true) { var { exports } = { exports: {} }; } exports.fake = 1; })();\n",
            )
            .is_empty(),
            "nested hoisted `var {{exports}}` must suppress the IIFE body"
        );
        assert_eq!(
            extract_cjs_named_exports(
                "(function () { function inner() { var exports = {}; } exports.real = 1; })();\n",
            ),
            vec!["real".to_owned()],
            "a `var exports` inside a nested function must not suppress the IIFE body"
        );
    }

    // A webpack wrapper with a huge parameter list (and many
    // non-matching `module.exports = <other>()` statements before the
    // real factory assignment) must stay linear: parameters beyond
    // the call's argument count are never indexed (one budget tick
    // each only up to `call.args.len()`), and factory lookup is a
    // hashmap hit rather than an O(P) scan per statement. Async /
    // generator wrappers and empty-argument calls are not entries.
    #[cfg(feature = "cjs-exports")]
    #[test]
    fn webpack_entry_huge_params_stay_linear_and_guarded() {
        let mut params = String::from("root, factory");
        for idx in 0..4000 {
            params.push_str(&format!(", p{idx}"));
        }
        let mut misses = String::new();
        for idx in 0..2000 {
            misses.push_str(&format!("module.exports = notAParam{idx}();\n"));
        }
        let entry = r#"function () {
            return (function (modules) {
                function __webpack_require__(moduleId) { return modules[moduleId].exports; }
                return __webpack_require__(0);
            })([function (module, exports, __webpack_require__) {
                exports.ok = 1;
            }]);
        }"#;
        let huge = format!(
            "(function ({params}) {{ {misses} module.exports = factory(); }})\
             (this, {entry});\n"
        );
        assert_eq!(
            extract_cjs_named_exports(&huge),
            vec!["ok".to_owned()],
            "huge-param webpack entry must still resolve its entry module"
        );

        // Async and generator wrappers are never webpack entries.
        for wrapper in [
            "async function (root, factory)",
            "function* (root, factory)",
        ] {
            let source = format!("({wrapper} {{ module.exports = factory(); }})(this, {entry});\n");
            assert!(
                extract_cjs_named_exports(&source).is_empty(),
                "async/generator wrapper must not be entered: `{source}`"
            );
        }
        // Empty-argument call: no factory can be supplied.
        let empty = format!(
            "(function (root, factory) {{ module.exports = factory(); }})();\n\
             var unused = {entry};\n"
        );
        assert!(
            extract_cjs_named_exports(&empty).is_empty(),
            "empty-args webpack call must not be entered"
        );
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn following_reexports_honors_depth_file_and_cycle_caps() {
        let names = named_exports_following(
            "d0.js",
            "exports.d0 = 1;\n__exportStar(require(\"./d1.js\"), exports);\n",
            |parent, spec| {
                let parent_depth = parent
                    .strip_prefix('d')
                    .and_then(|rest| rest.strip_suffix(".js"))
                    .and_then(|rest| rest.parse::<usize>().ok())?;
                let child = format!("./d{}.js", parent_depth + 1);
                if spec != child || parent_depth >= 17 {
                    return None;
                }
                let next = parent_depth + 1;
                let source = if next == 17 {
                    "exports.d17 = 1;\n".to_owned()
                } else {
                    format!(
                        "exports.d{next} = 1;\n__exportStar(require(\"./d{}.js\"), exports);\n",
                        next + 1
                    )
                };
                Some((format!("d{next}.js"), source))
            },
        );
        assert!(names.contains(&"d0".to_owned()), "{names:?}");
        assert!(names.contains(&"d16".to_owned()), "{names:?}");
        assert!(!names.contains(&"d17".to_owned()), "{names:?}");

        let mut wide = String::from("exports.root = 1;\n");
        for index in 0..64 {
            wide.push_str(&format!(
                "__exportStar(require(\"./c{index}.js\"), exports);\n"
            ));
        }
        let wide_names = named_exports_following("root.js", &wide, |_parent, spec| {
            let index = spec.strip_prefix("./c")?.strip_suffix(".js")?;
            Some((format!("c{index}.js"), format!("exports.c{index} = 1;\n")))
        });
        assert!(wide_names.contains(&"c62".to_owned()), "{wide_names:?}");
        assert!(
            !wide_names.contains(&"c63".to_owned()),
            "file 65 must be omitted: {wide_names:?}"
        );

        let mut calls = 0usize;
        let cycle = named_exports_following(
            "a.js",
            "exports.fromA = 1;\n__exportStar(require(\"./b.js\"), exports);\n",
            |parent, spec| {
                calls += 1;
                if parent == "a.js" && spec == "./b.js" {
                    return Some((
                        "b.js".to_owned(),
                        "exports.fromB = 1;\n__exportStar(require(\"./a.js\"), exports);\n"
                            .to_owned(),
                    ));
                }
                // Returning a.js again is what makes `!seen.insert` run. `None`
                // here never reaches the cycle guard.
                if parent == "b.js" && spec == "./a.js" {
                    return Some((
                        "a.js".to_owned(),
                        "exports.fromA = 1;\n__exportStar(require(\"./b.js\"), exports);\n"
                            .to_owned(),
                    ));
                }
                None
            },
        );
        assert!(
            calls < 8,
            "cycle must stop at the seen-set, not the file cap: {calls} loader calls"
        );
        assert!(cycle.contains(&"fromA".to_owned()), "{cycle:?}");
        assert!(cycle.contains(&"fromB".to_owned()), "{cycle:?}");
        assert_eq!(cycle.len(), 2, "{cycle:?}");
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn umd_argument_without_an_exports_invocation_is_not_an_export() {
        let source = "(function () {})(function (exports) { exports.notExported = 1; });\n";
        assert!(
            extract_cjs_named_exports(source).is_empty(),
            "{:?}",
            extract_cjs_named_exports(source)
        );
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn deeply_nested_source_does_not_parse() {
        let nested = format!("{}{}", "(".repeat(1000), ")".repeat(1000));
        assert!(extract_cjs_named_exports(&nested).is_empty());
        assert!(!looks_like_esm_syntax(&nested));
    }

    // Unit test category: bounds check on pre-parse screening and AST walker.
    #[cfg(feature = "cjs-exports")]
    #[test]
    fn pre_parse_and_walker_bounds_prevent_deep_chains_and_unbounded_visits() {
        // Deep flat binary chain (> 128) is stopped before deno_ast runs.
        let mut binary_chain = String::from("exports.ok = 1;\nconst v = a");
        for _ in 0..5_000 {
            binary_chain.push_str(" + b");
        }
        binary_chain.push_str(";\n");
        assert!(!export_parse_within_limits(&binary_chain));
        assert!(extract_cjs_named_exports(&binary_chain).is_empty());
        assert!(!looks_like_esm_syntax(&format!(
            "export const x = a{};\n",
            " + b".repeat(5_000)
        )));

        // Deep unbraced `if` chain (> 128) is stopped before deno_ast runs.
        let unbraced_if = format!("{}exports.ok = 1;\n", "if (x) ".repeat(5_000));
        assert!(!export_parse_within_limits(&unbraced_if));
        assert!(extract_cjs_named_exports(&unbraced_if).is_empty());

        // Deep `else if` chain (> 128) is stopped before deno_ast runs.
        let mut else_if_chain = String::from("if (x) {}");
        for _ in 0..5_000 {
            else_if_chain.push_str(" else if (x) {}");
        }
        assert!(!export_parse_within_limits(&else_if_chain));

        // Huge chained assignments (> 128) are stopped cleanly and stay bounded.
        let huge_assign = format!("{}({{ ok: 1 }});\n", "module.exports = ".repeat(5_000));
        assert!(!export_parse_within_limits(&huge_assign));
        assert!(extract_cjs_named_exports(&huge_assign).is_empty());

        // Deeply nested member / ternary / unary chains (> 128) are stopped cleanly.
        let member_chain = format!("obj{};\n", ".prop".repeat(5_000));
        assert!(!export_parse_within_limits(&member_chain));
        let ternary_chain = format!("{}x;\n", "a ? b : ".repeat(300));
        assert!(!export_parse_within_limits(&ternary_chain));
        let unary_chain = format!("{}x;\n", "!".repeat(300));
        assert!(!export_parse_within_limits(&unary_chain));

        // String, regex, and comment interiors do not count as syntax nesting or chains.
        let benign_with_literals = format!(
            "const s = \"{}\";\nconst r = /{}/;\n/* {} {} */\n// {}\nexports.survived = 1;\n",
            "(".repeat(400),
            "(".repeat(400),
            "if (x) ".repeat(400),
            " + b".repeat(400),
            "module.exports = ".repeat(400),
        );
        assert!(export_parse_within_limits(&benign_with_literals));
        assert_eq!(
            extract_cjs_named_exports(&benign_with_literals),
            vec!["survived".to_owned()]
        );

        // Many semicolon-free statements and wide object literals do not false-positive.
        let mut asi_lines = String::new();
        for idx in 0..300 {
            asi_lines.push_str(&format!("const v{idx} = a + b\nexports.e{idx} = v{idx}\n"));
        }
        assert!(export_parse_within_limits(&asi_lines));
        let wide_names = extract_cjs_named_exports(&asi_lines);
        assert_eq!(wide_names.len(), 300);

        // Nesting between 65 and 128 passes pre-parse and exercises AST walker depth <= 64.
        let depth_80 = format!(
            "exports.shallow = 1;\n{}(exports.tooDeep = 1){};\n",
            "(".repeat(80),
            ")".repeat(80)
        );
        assert!(export_parse_within_limits(&depth_80));
        assert_eq!(
            extract_cjs_named_exports(&depth_80),
            vec!["shallow".to_owned()]
        );

        // Wide flat AST exercises the shared 50_000 visit budget without exceeding it.
        let mut many_stmts = String::new();
        for idx in 0..20_000 {
            many_stmts.push_str(&format!("exports.k{idx} = 1;\n"));
        }
        assert!(export_parse_within_limits(&many_stmts));
        let partial = extract_cjs_named_exports(&many_stmts);
        assert!(!partial.is_empty());
        assert!(partial.len() < 20_000);
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_conditional_expr_and_try_finally_preserve_exports() {
        let ternary_reexport = r#"
            module.exports = process.env.PROD ? require("./prod.js") : require("./dev.js");
        "#;
        let scan = scan_cjs_exports(ternary_reexport);
        assert_eq!(
            scan.reexports,
            vec!["./prod.js".to_owned(), "./dev.js".to_owned()]
        );

        let ternary_objects_and_bags = r#"
            var __export = (target, all) => {};
            var __toCommonJS = (mod) => mod;
            var aBag = {};
            var bBag = {};
            __export(aBag, { fromBagA: () => 1 });
            __export(bBag, { fromBagB: () => 2 });
            module.exports = flag ? { litA: 1 } : __toCommonJS(bBag);
            module.exports = other ? aBag : ({ litB: 2 });
        "#;
        assert_eq!(
            extract_cjs_named_exports(ternary_objects_and_bags),
            vec![
                "fromBagA".to_owned(),
                "fromBagB".to_owned(),
                "litA".to_owned(),
                "litB".to_owned(),
            ]
        );

        let logical_reexport = r#"
            module.exports = cached || require("./fallback.js");
            module.exports = enabled && require("./enabled.js");
        "#;
        assert_eq!(
            scan_cjs_exports(logical_reexport).reexports,
            vec!["./fallback.js".to_owned(), "./enabled.js".to_owned()]
        );

        let try_finally = r#"
            try {
                exports.inTry = 1;
            } catch (err) {
                exports.inCatch = 1;
            } finally {
                exports.inFinally = 1;
                module.exports = require("./finally-child.js");
            }
        "#;
        let tf_scan = scan_cjs_exports(try_finally);
        assert_eq!(
            tf_scan.names,
            vec![
                "inCatch".to_owned(),
                "inFinally".to_owned(),
                "inTry".to_owned(),
            ]
        );
        assert_eq!(tf_scan.reexports, vec!["./finally-child.js".to_owned()]);
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn resolved_reexports_dedup_canonical_targets_and_enforce_attempt_and_byte_budgets() {
        // 1. Multiple relative spellings resolving to the same canonical target read once.
        let root_dups = r#"
            __exportStar(require("./a"), exports);
            __exportStar(require("./a.js"), exports);
            __exportStar(require("./sub/../a.js"), exports);
            __exportStar(require("./b.js"), exports);
        "#;
        let mut read_counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        let names = named_exports_following_resolved(
            "npm://host/pkg/1.0.0/0/index.js",
            root_dups,
            |_parent, spec| {
                if matches!(spec, "./a" | "./a.js" | "./sub/../a.js") {
                    return Some(CjsReexportTarget {
                        key: "npm://host/pkg/1.0.0/0/a.js".to_owned(),
                        declared_bytes: 20,
                    });
                }
                if spec == "./b.js" {
                    return Some(CjsReexportTarget {
                        key: "npm://host/pkg/1.0.0/0/b.js".to_owned(),
                        declared_bytes: 20,
                    });
                }
                None
            },
            |key| {
                *read_counts.entry(key.to_owned()).or_insert(0) += 1;
                if key.ends_with("/a.js") {
                    Some("exports.alpha = 1;\n".to_owned())
                } else if key.ends_with("/b.js") {
                    Some("exports.beta = 2;\n".to_owned())
                } else {
                    None
                }
            },
        );
        assert_eq!(names, vec!["alpha".to_owned(), "beta".to_owned()]);
        assert_eq!(
            read_counts.get("npm://host/pkg/1.0.0/0/a.js"),
            Some(&1),
            "canonical dedup must prevent repeated reads: {read_counts:?}"
        );
        assert_eq!(read_counts.get("npm://host/pkg/1.0.0/0/b.js"), Some(&1));

        // 2. Misses count toward MAX_REEXPORT_ATTEMPTS (128).
        let mut many_misses = String::new();
        for idx in 0..MAX_REEXPORT_ATTEMPTS {
            many_misses.push_str(&format!(
                "__exportStar(require(\"./miss{idx}.js\"), exports);\n"
            ));
        }
        many_misses.push_str("__exportStar(require(\"./after.js\"), exports);\n");
        let mut resolve_calls = 0usize;
        let mut read_calls = 0usize;
        let after_misses = named_exports_following_resolved(
            "root.js",
            &many_misses,
            |_parent, spec| {
                resolve_calls += 1;
                if spec == "./after.js" {
                    Some(CjsReexportTarget {
                        key: "after.js".to_owned(),
                        declared_bytes: 20,
                    })
                } else {
                    None
                }
            },
            |_key| {
                read_calls += 1;
                Some("exports.never = 1;\n".to_owned())
            },
        );
        assert_eq!(resolve_calls, MAX_REEXPORT_ATTEMPTS);
        assert_eq!(read_calls, 0);
        assert!(after_misses.is_empty());

        // 3. Cumulative byte budget (4 MiB) + per-file >2 MiB check prevent reading excess bytes.
        let mut byte_heavy = String::new();
        byte_heavy.push_str("__exportStar(require(\"./too_big_single.js\"), exports);\n");
        for idx in 0..4 {
            byte_heavy.push_str(&format!(
                "__exportStar(require(\"./chunk{idx}.js\"), exports);\n"
            ));
        }
        let chunk_size = 1_500_000usize;
        let mut reads = Vec::new();
        let chunk_names = named_exports_following_resolved(
            "root.js",
            &byte_heavy,
            |_parent, spec| {
                if spec == "./too_big_single.js" {
                    return Some(CjsReexportTarget {
                        key: "too_big_single.js".to_owned(),
                        declared_bytes: 2 * 1024 * 1024 + 1,
                    });
                }
                let idx = spec.strip_prefix("./chunk")?.strip_suffix(".js")?;
                Some(CjsReexportTarget {
                    key: format!("chunk{idx}.js"),
                    declared_bytes: chunk_size as u64,
                })
            },
            |key| {
                reads.push(key.to_owned());
                let idx = key.strip_prefix("chunk")?.strip_suffix(".js")?;
                let mut src = format!("exports.k{idx} = 1;\n");
                if src.len() < chunk_size {
                    src.push_str(&" ".repeat(chunk_size - src.len()));
                }
                Some(src)
            },
        );
        // `too_big_single.js` (>2 MiB) skipped before read; chunk0 + chunk1 (3.0 MB) fit <=4 MiB;
        // chunk2 + chunk3 (4.5 MB) exceed 4 MiB and are skipped before reading.
        assert_eq!(reads, vec!["chunk0.js".to_owned(), "chunk1.js".to_owned()]);
        assert_eq!(chunk_names, vec!["k0".to_owned(), "k1".to_owned()]);
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn extract_conditional_module_exports_reexports_and_esbuild_bags() {
        let react_entry = r#"
            'use strict';
            if (process.env.NODE_ENV === 'production') {
                module.exports = require('./cjs/react.production.js');
            } else {
                module.exports = require('./cjs/react.development.js');
            }
        "#;
        let scan = scan_cjs_exports(react_entry);
        assert_eq!(
            scan.reexports,
            vec![
                "./cjs/react.production.js".to_owned(),
                "./cjs/react.development.js".to_owned(),
            ]
        );
        let followed = named_exports_following("index.js", react_entry, |_parent, spec| {
            if spec == "./cjs/react.production.js" {
                return Some((
                    "cjs/react.production.js".to_owned(),
                    "exports.forwardRef = function(){}; exports.useState = function(){};\n"
                        .to_owned(),
                ));
            }
            if spec == "./cjs/react.development.js" {
                return Some((
                    "cjs/react.development.js".to_owned(),
                    "exports.jsx = function(){};\n".to_owned(),
                ));
            }
            None
        });
        assert_eq!(
            followed,
            vec![
                "forwardRef".to_owned(),
                "jsx".to_owned(),
                "useState".to_owned()
            ]
        );

        let esbuild_bundle = r#"
            var __export = (target, all) => {
                for (var name in all) __defProp(target, name, { get: all[name], enumerable: true });
            };
            var __toCommonJS = (mod) => __copyProps(__defProp({}, "__esModule", { value: true }), mod);
            var internal_exports = {};
            __export(internal_exports, {
                internalOnly: () => internalOnly,
            });
            var node_exports = {};
            __export(node_exports, {
                build: () => build,
                transformSync: () => transformSync,
                default: () => node_default,
            });
            module.exports = __toCommonJS(node_exports);
            0 && (module.exports = {
                version,
            });
        "#;
        let names = extract_cjs_named_exports(esbuild_bundle);
        assert_eq!(
            names,
            vec![
                "build".to_owned(),
                "transformSync".to_owned(),
                "version".to_owned()
            ]
        );
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn pre_parse_rejects_postfix_numeric_and_mixed_chains_before_swc() {
        let cases = [
            ("postfix_calls", format!("f{};\n", "()".repeat(20_000))),
            ("postfix_arg_calls", format!("f{};\n", "(x)".repeat(20_000))),
            ("grouped_calls", format!("(f){};\n", "(x)".repeat(20_000))),
            ("computed_members", format!("f{};\n", "[x]".repeat(20_000))),
            ("optional_calls", format!("f{};\n", "?.()".repeat(500))),
            ("optional_computed", format!("f{};\n", "?.[x]".repeat(500))),
            ("optional_members", format!("f{};\n", "?.a".repeat(500))),
            ("double_dot_numeric", format!("1.{};\n", ".x".repeat(500))),
            (
                "float_numeric_member",
                format!("1.0{};\n", ".x".repeat(500)),
            ),
            ("hex_numeric_member", format!("0x1{};\n", ".x".repeat(500))),
            ("bin_numeric_member", format!("0b1{};\n", ".x".repeat(500))),
            ("oct_numeric_member", format!("0o1{};\n", ".x".repeat(500))),
            ("legacy_oct_member", format!("07{};\n", ".x".repeat(500))),
            ("leading_dot_member", format!(".5{};\n", ".x".repeat(500))),
            ("bigint_member", format!("1n{};\n", ".x".repeat(500))),
            ("exp_member", format!("1e2{};\n", ".x".repeat(500))),
            (
                "mixed_postfix",
                format!("((f()[x])()[x]){};\n", "()[x]".repeat(500)),
            ),
            (
                "mixed_nested",
                format!("{}f(){};\n", "(".repeat(100), ")[x]()[x]".repeat(100)),
            ),
            (
                "exponential_postfix_frames",
                format!(
                    "{}f{};\n",
                    "(".repeat(64),
                    format!("){}", "[x]".repeat(64)).repeat(64)
                ),
            ),
            (
                "sum_across_frames",
                format!("{}x{};\n", "(a + ".repeat(70), ")".repeat(70)),
            ),
            ("tagged_templates", format!("f{};\n", "`a`".repeat(500))),
            ("unary_bang_tilde", format!("{}x;\n", "!~".repeat(200))),
            ("prefix_keywords", format!("{}x;\n", "await ".repeat(200))),
            ("ternary_chain", format!("{}x;\n", "a ? b : ".repeat(200))),
            ("arrow_chain", format!("{}x;\n", "a => ".repeat(200))),
        ];

        for (label, payload) in cases {
            assert!(
                !export_parse_within_limits(&payload),
                "{label} must fail pre-parse screening"
            );
            // Put `exports.ok = 1;` BEFORE the hostile payload: if SWC had parsed it,
            // `extract_cjs_named_exports` would return `["ok"]`. Empty proves pre-parse
            // rejected BEFORE SWC ever ran.
            let cjs_guarded = format!("exports.ok = 1;\n{payload}");
            assert!(
                extract_cjs_named_exports(&cjs_guarded).is_empty(),
                "{label} must reject before SWC parses exports.ok"
            );
            let esm_guarded = format!("export const ok = 1;\n{payload}");
            assert!(
                !looks_like_esm_syntax(&esm_guarded),
                "{label} must reject in looks_like_esm_syntax before SWC parses"
            );
        }

        // TS generic chains with commas inside `<...>` are also bounded before parsing.
        let ts_generics = format!("type T = {}1{};\n", "A<1, ".repeat(300), ", 2>".repeat(300));
        assert!(!structural_parse_within_limits(
            &ts_generics,
            256,
            true,
            true
        ));
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn regex_after_return_and_keywords_and_wide_flat_bundles_pass_screening() {
        let return_regex = format!(
            "function f() {{ return /{}/; }}\nexports.ok = 1;\n",
            "\\(".repeat(400)
        );
        assert!(export_parse_within_limits(&return_regex));
        assert_eq!(
            extract_cjs_named_exports(&return_regex),
            vec!["ok".to_owned()]
        );

        let keyword_regexes = format!(
            r#"
            function* g() {{ yield /{p400}/; }}
            async function a() {{ await /{p400}/; await /\)/; }}
            const arr_async = async () => await /{p400}/;
            const obj_async = {{ async m() {{ await /{p400}/; }}, *g() {{ yield /{p400}/; }} }};
            class ClsAsync {{ async m() {{ await /{p400}/; }} *g() {{ yield /{p400}/; }} }}
            function t() {{ throw /{p}/; }}
            switch (x) {{ case /{p}/: {{ return /{p}/; }} default: {{ return /{p}/; }} }}
            const c1 = typeof /{p}/;
            const c2 = void /{p}/;
            const c3 = delete /{p}/;
            const c4 = "a" in /{p}/;
            const c5 = x instanceof /{p}/;
            for (const item of /{p400}/) {{}}
            const c6 = new /{p}/;
            do /{p}/; while (false);
            if (false) {{}} else /{p}/;
            function eq() {{ return /={p}/; }}
            const gt_re = a > /{p400}/;
            const gt_cmp_re = a < b && c > /{p400}/;
            exports.survived = 1;
            "#,
            p = "\\(".repeat(200),
            p400 = "\\(".repeat(400),
        );
        assert!(export_parse_within_limits(&keyword_regexes));
        assert_eq!(
            extract_cjs_named_exports(&keyword_regexes),
            vec!["survived".to_owned()]
        );

        // Large flat real-world bundle shapes (many functions, newline-ASI arrows,
        // class methods, numeric literals like `1..toString`, wide objects/arrays) pass.
        let mut flat_bundle = String::new();
        for idx in 0..400 {
            flat_bundle.push_str(&format!(
                "function fn{idx}(a, b) {{ return a + b; }}\nconst ar{idx} = x => {{}}\n"
            ));
        }
        flat_bundle.push_str("class Big {\n");
        for idx in 0..300 {
            flat_bundle.push_str(&format!("  m{idx}() {{ return {idx}; }}\n"));
        }
        flat_bundle.push_str("}\n");
        flat_bundle.push_str(
            "const nums = 1_000_000n + 0xff_ffn + 0b1010n + 0o77n + .5e+2 + Number(1..toString(16));\n",
        );
        flat_bundle.push_str("exports.finalName = nums;\n");
        assert!(export_parse_within_limits(&flat_bundle));
        assert_eq!(
            extract_cjs_named_exports(&flat_bundle),
            vec!["finalName".to_owned()]
        );
    }

    #[cfg(feature = "cjs-exports")]
    #[test]
    fn legacy_named_exports_following_does_not_retain_rejected_oversized_strings() {
        let mut root = String::from("exports.root = 1;\n");
        for idx in 0..5 {
            root.push_str(&format!(
                "__exportStar(require(\"./big{idx}.js\"), exports);\n"
            ));
        }
        root.push_str("__exportStar(require(\"./small.js\"), exports);\n");

        let mut big_count = 0usize;
        let names = named_exports_following("root.js", &root, |_parent, spec| {
            if spec.starts_with("./big") {
                big_count += 1;
                let mut oversized = String::with_capacity(MAX_CJS_EXPORT_SOURCE_BYTES + 32);
                oversized.push_str("exports.never = 1;\n");
                let pad = MAX_CJS_EXPORT_SOURCE_BYTES + 16 - oversized.len();
                oversized.push_str(&" ".repeat(pad));
                return Some((spec.trim_start_matches("./").to_owned(), oversized));
            }
            if spec == "./small.js" {
                return Some(("small.js".to_owned(), "exports.kept = 1;\n".to_owned()));
            }
            None
        });
        assert_eq!(big_count, 5);
        assert_eq!(names, vec!["kept".to_owned(), "root".to_owned()]);
    }

    // Unit test (critical hot-path parser/bounds check) + public parser-backed contracts.
    #[cfg(feature = "cjs-exports")]
    #[test]
    fn lexer_terminators_ternary_regex_class_heritage_and_ts_chains_agree_with_swc() {
        // 1. All 4 ECMAScript line terminators (\n, \r, U+2028, U+2029) terminate line comments,
        //    HTML comments, and shebangs identically to SWC, so trailing deep trees reject pre-parse.
        let deep_expr = format!("{}1{}", "(".repeat(200), ")".repeat(200));
        for (name, sep) in [
            ("lf", "\n"),
            ("cr", "\r"),
            ("ls_2028", "\u{2028}"),
            ("ps_2029", "\u{2029}"),
        ] {
            let line_cmt = format!("exports.ok = 1;\n// comment{sep}{deep_expr};\n");
            assert!(
                !export_parse_within_limits(&line_cmt),
                "line comment {name} must terminate before deep expr"
            );
            assert!(
                extract_cjs_named_exports(&line_cmt).is_empty(),
                "line comment {name} must reject before SWC parses exports.ok"
            );

            let html_open = format!("exports.ok = 1;\n<!-- \"\\{sep}{deep_expr};\n");
            assert!(
                !export_parse_within_limits(&html_open),
                "HTML open comment {name} must terminate before deep expr"
            );
            assert!(extract_cjs_named_exports(&html_open).is_empty());

            let html_close = format!("exports.ok = 1;\n--> \"\\{sep}{deep_expr};\n");
            assert!(
                !export_parse_within_limits(&html_close),
                "HTML close comment {name} must terminate before deep expr"
            );
            assert!(extract_cjs_named_exports(&html_close).is_empty());

            let shebang = format!("#!/usr/bin/env node{sep}exports.ok = 1; {deep_expr};\n");
            assert!(
                !export_parse_within_limits(&shebang),
                "shebang {name} must terminate before deep expr"
            );
            assert!(extract_cjs_named_exports(&shebang).is_empty());
        }
        // Block comment containing U+2028 / U+2029 marks newline so trailing `-->` is a line comment.
        let block_ls_html_close =
            format!("exports.ok = 1;\n/* \u{2028} */ --> \"\\\n{deep_expr};\n");
        assert!(!export_parse_within_limits(&block_ls_html_close));
        assert!(extract_cjs_named_exports(&block_ls_html_close).is_empty());

        // 2. Regex literal immediately after ternary `?` and `a > /.../` (JS & TS) is accepted.
        let ternary_regex = format!(
            "const r = true ? /{p}/ : /x/;\nconst g = a > /{p}/;\nconst g2 = a < b && c > /{p}/;\nexports.ok = 1;\n",
            p = "\\(".repeat(400),
        );
        assert!(export_parse_within_limits(&ternary_regex));
        assert!(structural_parse_within_limits(
            &ternary_regex,
            256,
            true,
            true
        ));
        assert_eq!(
            extract_cjs_named_exports(&ternary_regex),
            vec!["ok".to_owned()]
        );

        // 3. JS & cross-mode chains (class heritage, decorators, nested labels including
        //    Unicode escapes and ASI-preceded labels, newline-separated `if` chains) reject
        //    BEFORE SWC parses in BOTH JS (`is_ts = false`) and TS (`is_ts = true`).
        let js_chains = [
            (
                "class_extends_single",
                format!(
                    "const C = {} null {};\n",
                    "class extends ".repeat(300),
                    " {}".repeat(300)
                ),
            ),
            (
                "class_extends_newline",
                format!(
                    "const C = {} null {};\n",
                    "class\n extends\n ".repeat(300),
                    " {}".repeat(300)
                ),
            ),
            (
                "class_decl_extends",
                format!(
                    "class Root extends {} null {} {{}};\n",
                    "class extends ".repeat(300),
                    " {}".repeat(300)
                ),
            ),
            (
                "decorator_single",
                format!("{}class C {{}}\n", "@d ".repeat(300)),
            ),
            (
                "decorator_newline",
                format!("{}class C {{}}\n", "@d()\n".repeat(300)),
            ),
            (
                "if_label_chain",
                format!("if (true) {}1;\n", "lbl: ".repeat(300)),
            ),
            (
                "unbraced_if_newline_chain",
                format!("{}1;\n", "if (a)\n".repeat(300)),
            ),
            (
                "unicode_escape_mid_label_chain",
                (0..300)
                    .map(|idx| format!("a\\u0062{idx}: "))
                    .collect::<String>()
                    + ";\n",
            ),
            (
                "unicode_escape_start_label_chain",
                (0..300)
                    .map(|idx| format!("\\u0061{idx}: "))
                    .collect::<String>()
                    + ";\n",
            ),
            (
                "unicode_escape_braced_label_chain",
                (0..300)
                    .map(|idx| format!("a\\u{{62}}{idx}: "))
                    .collect::<String>()
                    + ";\n",
            ),
            (
                "asi_preceded_label_chain",
                format!(
                    "let x = 1\n{};\n",
                    (0..300)
                        .map(|idx| format!("a\\u0062{idx}:\n"))
                        .collect::<String>()
                ),
            ),
        ];

        for (label, payload) in js_chains {
            assert!(
                !structural_parse_within_limits(&payload, 128, false, false),
                "{label} must fail 128-depth JS structural screening"
            );
            assert!(
                !structural_parse_within_limits(&payload, 256, true, true),
                "{label} must fail 256-depth TS structural screening"
            );
            let cjs_guarded = format!("exports.ok = 1;\n{payload}");
            assert!(
                extract_cjs_named_exports(&cjs_guarded).is_empty(),
                "{label} must reject before SWC parses exports.ok"
            );
            let esm_guarded = format!("export const ok = 1;\n{payload}");
            assert!(
                !looks_like_esm_syntax(&esm_guarded),
                "{label} must reject in looks_like_esm_syntax before SWC parses"
            );
        }

        // 4. Genuine TS prefix/assertion chains (including newline-after-operator and escaped
        //    contextual keywords) reject BEFORE SWC parses in TS mode (`is_ts = true`).
        let ts_chains = [
            (
                "as_single",
                format!("const x = y{};\n", " as T".repeat(300)),
            ),
            (
                "as_after_newline",
                format!("const x = y{};\n", " as\n T".repeat(300)),
            ),
            (
                "as_ls_after_newline",
                format!("const x = y{};\n", " as\u{2028}T".repeat(300)),
            ),
            (
                "as_escaped_ident",
                format!("const x = y{};\n", " a\\u0073 T".repeat(300)),
            ),
            (
                "as_const_chain",
                format!("const x = y{};\n", " as const".repeat(300)),
            ),
            (
                "satisfies_single",
                format!("const x = y{};\n", " satisfies T".repeat(300)),
            ),
            (
                "satisfies_after_newline",
                format!("const x = y{};\n", " satisfies\n T".repeat(300)),
            ),
            (
                "satisfies_ls_after_newline",
                format!("const x = y{};\n", " satisfies\u{2028}T".repeat(300)),
            ),
            (
                "keyof_chain",
                format!("type T = {}X;\n", "keyof ".repeat(300)),
            ),
            (
                "keyof_newline",
                format!("type T = {}X;\n", "keyof\n ".repeat(300)),
            ),
            (
                "keyof_escaped",
                format!("type T = {}X;\n", "k\\u0065yof ".repeat(300)),
            ),
            (
                "readonly_chain",
                format!("type T = {}X[];\n", "readonly ".repeat(300)),
            ),
            (
                "unique_chain",
                format!("type T = {}symbol;\n", "unique ".repeat(300)),
            ),
            (
                "infer_extends_chain",
                format!(
                    "type T<A> = A extends {}Z ? 1 : 2;\n",
                    "infer U extends ".repeat(300)
                ),
            ),
            (
                "this_is_chain",
                format!("type T = {}this;\n", "this is ".repeat(300)),
            ),
            (
                "asserts_this_is_chain",
                format!("type T = {}any;\n", "asserts this is ".repeat(300)),
            ),
        ];

        for (label, payload) in ts_chains {
            assert!(
                !structural_parse_within_limits(&payload, 256, true, true),
                "{label} must fail 256-depth TS structural screening"
            );
            let ts_guarded = format!("export const ok = 1;\n{payload}");
            let err = crate::esm_static::scan_esm_static("chain.ts", &ts_guarded)
                .expect_err(&format!("{label} must reject BEFORE SWC parses"));
            assert!(
                err.contains("nesting or chain limit"),
                "{label} must fail pre-parse in TS, got: {err}"
            );
        }

        // Verify SWC itself rejects `const x = y\n as T` / `const x = y\n satisfies T` (`[no LineTerminator here]`).
        for invalid_nl in [
            "export const ok = 1;\nconst x = y\n as T;\n",
            "export const ok = 1;\nconst x = (y\n as T);\n",
            "export const ok = 1;\nconst x = y\n satisfies T;\n",
        ] {
            let err = crate::esm_static::scan_esm_static("nl_as.ts", invalid_nl)
                .expect_err("newline before as/satisfies must fail SWC parse");
            assert!(
                !err.contains("nesting or chain limit"),
                "unexpected pre-parse limit error: {err}"
            );
        }

        // 5. Division-vs-regex bypass regressions: generic closes `>`, contextual keywords,
        //    property accesses after `.`/`?.`, and `as void`/`satisfies void`/`as Foo | void`
        //    (both top-level and inside object property values) MUST NOT admit regex.
        let deep_bang = "!".repeat(400);
        let ts_division_bypasses = [
            (
                "as_generic_gt_div",
                format!("const x = y as Box<T> / {deep_bang}x / y;\n"),
            ),
            (
                "satisfies_generic_gt_div",
                format!("const x = y satisfies Box<T> / {deep_bang}x / y;\n"),
            ),
            (
                "generic_expr_gt_div",
                format!("const x = Foo<Bar> / {deep_bang}x / y;\n"),
            ),
            (
                "as_nested_generic_gt_div",
                format!("const x = y as Box<Box<T>> / {deep_bang}x / y;\n"),
            ),
            (
                "as_void_div",
                format!("const x = y as void / {deep_bang}x / y;\n"),
            ),
            (
                "as_union_void_div",
                format!("const x = y as Foo | void / {deep_bang}x / y;\n"),
            ),
            (
                "obj_as_void_div",
                format!("const z = {{ x: y as void / {deep_bang}x / y }};\n"),
            ),
            (
                "obj_as_union_void_div",
                format!("const z = {{ x: y as Foo | void / {deep_bang}x / y }};\n"),
            ),
            (
                "obj_satisfies_void_div",
                format!("const z = {{ x: y satisfies void / {deep_bang}x / y }};\n"),
            ),
            (
                "obj_satisfies_union_void_div",
                format!("const z = {{ x: y satisfies Foo | void / {deep_bang}x / y }};\n"),
            ),
            (
                "as_neg_lit_union_void_div",
                format!("const x = y as -1 | void / {deep_bang}x / y;\n"),
            ),
            (
                "satisfies_neg_lit_union_void_div",
                format!("const x = y satisfies -1 | void / {deep_bang}x / y;\n"),
            ),
            (
                "obj_as_union_neg_lit_void_div",
                format!("const x = {{ a: y as Foo | -1 | void / {deep_bang}x / y }};\n"),
            ),
            (
                "as_neg_bigint_union_void_div",
                format!("const x = y as -1n | void / {deep_bang}x / y;\n"),
            ),
            (
                "as_pos_lit_union_void_div",
                format!("const x = y as +1 | void / {deep_bang}x / y;\n"),
            ),
            (
                "as_tuple_neg_lit_union_void_div",
                format!("const x = y as [-1] | void / {deep_bang}x / y;\n"),
            ),
            (
                "as_fn_type_neg_lit_union_void_div",
                format!("const x = y as () => -1 | void / {deep_bang}x / y;\n"),
            ),
        ];
        for (label, payload) in ts_division_bypasses {
            assert!(
                !structural_parse_within_limits(&payload, 256, true, true),
                "{label} must reject pre-parse in TS module"
            );
            assert!(
                !structural_parse_within_limits(&payload, 256, true, false),
                "{label} must reject pre-parse in TS script"
            );
            let err = crate::esm_static::scan_esm_static("div.ts", &payload)
                .expect_err(&format!("{label} must reject BEFORE SWC parses"));
            assert!(
                err.contains("nesting or chain limit"),
                "{label} must fail pre-parse (not post-parse collector), got: {err}"
            );
        }

        // Positive object-property unary `void` fixture (must remain unary `void` / regex allowed).
        let obj_unary_void = "const z = { x: void 0, r: void /foo/ };\nexports.ok = 1;\n";
        assert!(structural_parse_within_limits(
            obj_unary_void,
            256,
            true,
            true
        ));
        assert!(export_parse_within_limits(obj_unary_void));
        assert_eq!(
            extract_cjs_named_exports(obj_unary_void),
            vec!["ok".to_owned()]
        );
        let obj_unary_void_large = format!(
            "const z = {{ x: void 0, r: void /{}/ }};\nexports.ok = 1;\n",
            "\\(".repeat(400)
        );
        assert!(structural_parse_within_limits(
            &obj_unary_void_large,
            256,
            true,
            true
        ));
        assert_eq!(
            extract_cjs_named_exports(&obj_unary_void_large),
            vec!["ok".to_owned()]
        );

        // Non-async CJS script `await` division bypasses reject pre-parse (`is_module = false`).
        for (label, payload) in [
            (
                "ident_await",
                format!(
                    "const await = 8; const result = await / {deep_bang}1 / 2;\nexports.ok = 1;\n"
                ),
            ),
            (
                "nested_sync_arrow_in_async_await",
                format!(
                    "async function a() {{ const f = () => {{ const await = 8; return await / {deep_bang}1 / 2; }}; }}\nexports.ok = 1;\n"
                ),
            ),
            (
                "nested_sync_fn_in_async_await",
                format!(
                    "async function a() {{ function sync() {{ const await = 8; return await / {deep_bang}1 / 2; }} }}\nexports.ok = 1;\n"
                ),
            ),
        ] {
            assert!(
                !structural_parse_within_limits(&payload, 128, false, false),
                "{label} must fail pre-parse in JS script"
            );
            assert!(
                !structural_parse_within_limits(&payload, 256, true, false),
                "{label} must fail pre-parse in TS script"
            );
            assert!(
                extract_cjs_named_exports(&payload).is_empty(),
                "{label} must reject before SWC parses exports.ok in CJS"
            );
        }

        let shared_division_bypasses = [
            (
                "ident_as",
                format!("const as = 8; const result = as / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "ident_keyof",
                format!(
                    "const keyof = 8; const result = keyof / {deep_bang}1 / 2;\nexports.ok = 1;\n"
                ),
            ),
            (
                "ident_readonly",
                format!(
                    "const readonly = 8; const result = readonly / {deep_bang}1 / 2;\nexports.ok = 1;\n"
                ),
            ),
            (
                "ident_satisfies",
                format!(
                    "const satisfies = 8; const result = satisfies / {deep_bang}1 / 2;\nexports.ok = 1;\n"
                ),
            ),
            (
                "prop_await",
                format!("const result = obj.await / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "ident_yield",
                format!(
                    "const yield = 8; const result = yield / {deep_bang}1 / 2;\nexports.ok = 1;\n"
                ),
            ),
            (
                "nested_sync_arrow_in_gen_yield",
                format!(
                    "function* g() {{ const f = () => {{ const yield = 8; return yield / {deep_bang}1 / 2; }}; }}\nexports.ok = 1;\n"
                ),
            ),
            (
                "ident_of",
                format!("const of = 8; const result = of / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "for_semi_of",
                format!("for (;; of / {deep_bang}1 / 2) {{}}\nexports.ok = 1;\n"),
            ),
            (
                "ident_abstract",
                format!(
                    "const abstract = 8; const result = abstract / {deep_bang}1 / 2;\nexports.ok = 1;\n"
                ),
            ),
            (
                "stmt_abstract",
                format!("let abstract = 8;\nabstract / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "ident_is",
                format!("const is = 8; const result = is / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "ident_implements",
                format!(
                    "const implements = 8; const result = implements / {deep_bang}1 / 2;\nexports.ok = 1;\n"
                ),
            ),
            (
                "prop_return",
                format!("const result = obj.return / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "opt_prop_return",
                format!("const result = obj?.return / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "prop_in",
                format!("const result = obj.in / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "prop_new",
                format!("const result = obj.new / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
            (
                "prop_case",
                format!("const result = obj.case / {deep_bang}1 / 2;\nexports.ok = 1;\n"),
            ),
        ];
        for (label, payload) in shared_division_bypasses {
            assert!(
                !structural_parse_within_limits(&payload, 128, false, false),
                "{label} must fail pre-parse in JS"
            );
            assert!(
                !structural_parse_within_limits(&payload, 256, true, true),
                "{label} must fail pre-parse in TS"
            );
            assert!(
                extract_cjs_named_exports(&payload).is_empty(),
                "{label} must reject before SWC parses exports.ok in CJS"
            );
            let err = crate::esm_static::scan_esm_static("div.ts", &payload)
                .expect_err(&format!("{label} must reject BEFORE SWC parses in TS"));
            assert!(
                err.contains("nesting or chain limit"),
                "{label} must fail pre-parse in TS, got: {err}"
            );
        }

        // 6. Flat ASI JS & TS files with repeated contextual keywords on separate lines PASS.
        for kw in [
            "as",
            "keyof",
            "satisfies",
            "readonly",
            "abstract",
            "override",
        ] {
            let flat_asi = format!(
                "let {kw} = 1;\n{}export const ok = 1;\n",
                format!("{kw}\n").repeat(300)
            );
            assert!(
                structural_parse_within_limits(&flat_asi, 128, false, false),
                "flat ASI `{kw}` must pass JS guard"
            );
            assert!(
                structural_parse_within_limits(&flat_asi, 256, true, true),
                "flat ASI `{kw}` must pass TS guard"
            );
            let scan = crate::esm_static::scan_esm_static("flat_kw.ts", &flat_asi)
                .expect("flat ASI contextual keyword TS file must pass");
            assert!(!scan.top_level_await);

            let flat_cjs = format!(
                "let {kw} = 1;\n{}exports.ok = 1;\n",
                format!("{kw}\n").repeat(300)
            );
            assert_eq!(
                extract_cjs_named_exports(&flat_cjs),
                vec!["ok".to_owned()],
                "flat ASI `{kw}` must pass CJS export extraction"
            );
        }
        // `implements` is a valid identifier in sloppy CJS scripts (reserved only in strict/ESM mode).
        let flat_implements_cjs = format!(
            "let implements = 1;\n{}exports.ok = 1;\n",
            "implements\n".repeat(300)
        );
        assert!(structural_parse_within_limits(
            &flat_implements_cjs,
            128,
            false,
            false
        ));
        assert_eq!(
            extract_cjs_named_exports(&flat_implements_cjs),
            vec!["ok".to_owned()]
        );

        // 7. Ordinary flat classes, methods named after keywords, flat `as`/`as const`/`satisfies`/
        //    `keyof`/`readonly`, and wide import/export lists still pass screening.
        let mut flat_ts_and_classes = String::new();
        for idx in 0..300 {
            flat_ts_and_classes.push_str(&format!(
                "class C{idx} {{ class() {{}} extends() {{}} return() {{}} m{idx}() {{ return {idx}; }} }}\n"
            ));
            flat_ts_and_classes.push_str(&format!(
                "const v{idx} = x{idx} as const\nconst s{idx} = y{idx} satisfies Box<number>;\n"
            ));
        }
        flat_ts_and_classes.push_str("type K = keyof Record<string, readonly string[]>;\n");
        flat_ts_and_classes.push_str("exports.flatOk = 1;\n");
        assert!(structural_parse_within_limits(
            &flat_ts_and_classes,
            256,
            true,
            true
        ));
        assert!(export_parse_within_limits(&flat_ts_and_classes));

        // 8. Wide flat switch statements with empty fall-through clauses PASS while nested
        //    ternary case expressions and nested labels inside switch REJECT pre-parse.
        let wide_switch_cases = format!(
            "switch(x){{ {} }}\nexports.ok = 1;\n",
            (0..300).map(|i| format!("case {i}: ")).collect::<String>()
        );
        assert!(export_parse_within_limits(&wide_switch_cases));
        assert_eq!(
            extract_cjs_named_exports(&wide_switch_cases),
            vec!["ok".to_owned()]
        );

        let wide_switch_default = format!(
            "switch(x){{ default: {} }}\nexports.ok = 1;\n",
            (0..300).map(|i| format!("case {i}: ")).collect::<String>()
        );
        assert!(export_parse_within_limits(&wide_switch_default));
        assert_eq!(
            extract_cjs_named_exports(&wide_switch_default),
            vec!["ok".to_owned()]
        );

        let deep_case_ternary = format!(
            "exports.ok = 1;\nswitch(x){{ case {}1: break; }}\n",
            "a ? b : ".repeat(300)
        );
        assert!(!export_parse_within_limits(&deep_case_ternary));
        assert!(extract_cjs_named_exports(&deep_case_ternary).is_empty());

        let deep_switch_labels = format!(
            "exports.ok = 1;\nswitch(x){{ case 0: {}; break; }}\n",
            (0..300).map(|i| format!("lbl{i}: ")).collect::<String>()
        );
        assert!(!export_parse_within_limits(&deep_switch_labels));
        assert!(extract_cjs_named_exports(&deep_switch_labels).is_empty());

        // 9. Additional async-arrow / generator / ESM-module / conditional-void edge cases.
        let p400 = "\\(".repeat(400);
        let async_variants = format!(
            concat!(
                "const f1 = async x => await /{p}/;\n",
                "const f2 = async function() {{ return {{ a: await /{p}/ }}; }};\n",
                "const f3 = async () => ({{ a: await /{p}/ }});\n",
                "const f4 = async () => async () => await /{p}/;\n",
                "const f5 = async function*() {{ await /{p}/; yield /{p}/; }};\n",
                // Wrapped in an async function: a bare top-level `for await`
                // is invalid in the classic-script wrapper the extractor
                // parses, which deno_ast 0.54's parser now rejects.
                "async function af() {{ for await (const {{a}} of /{p}/) {{}} }}\n",
                "for (let of of /{p}/) {{}}\n",
                "exports.ok = 1;\n",
            ),
            p = p400
        );
        assert!(export_parse_within_limits(&async_variants));
        assert_eq!(
            extract_cjs_named_exports(&async_variants),
            vec!["ok".to_owned()]
        );

        let ts_async_generic = format!(
            "export const f = async <T>(x: T): Promise<void> => await /{}/;\n",
            p400
        );
        assert!(structural_parse_within_limits(
            &ts_async_generic,
            256,
            true,
            true
        ));
        assert!(crate::esm_static::scan_esm_static("async_gen.ts", &ts_async_generic).is_ok());

        let ts_cond_void_obj = format!(
            "export const z = {{ x: y as A extends B ? Foo : void / {}x / y }};\n",
            "!".repeat(400)
        );
        assert!(!structural_parse_within_limits(
            &ts_cond_void_obj,
            256,
            true,
            true
        ));
        let ts_cond_err = crate::esm_static::scan_esm_static("cond_void.ts", &ts_cond_void_obj)
            .expect_err("conditional type void in object must reject pre-parse");
        assert!(
            ts_cond_err.contains("nesting or chain limit"),
            "{ts_cond_err}"
        );

        let ts_ternary_then_unary_void =
            format!("export const z = {{ x: true ? y as void : void /{p400}/ }};\n");
        assert!(structural_parse_within_limits(
            &ts_ternary_then_unary_void,
            256,
            true,
            true
        ));
        assert!(
            crate::esm_static::scan_esm_static("ternary_void.ts", &ts_ternary_then_unary_void)
                .is_ok()
        );

        // `looks_like_esm_syntax` parses as Module, so top-level `await /<400x \(>/` passes
        // while `const await = 8; await / <400x !> / 2` and `obj.await / <400x !> / 2` return false.
        let tla_esm = format!("await /{p400}/;\nexport const ok = 1;\n");
        assert!(looks_like_esm_syntax(&tla_esm));
        assert!(!looks_like_esm_syntax(&format!(
            "export const ok = 1;\nconst await = 8; const r = await / {}1 / 2;\n",
            "!".repeat(400)
        )));
        assert!(!looks_like_esm_syntax(&format!(
            "export const ok = 1;\nconst r = obj.await / {}1 / 2;\n",
            "!".repeat(400)
        )));

        // 10. Ordinary subtraction (`a - /.../`) and TS subtraction after signed/normal types
        //     keep regex eligibility intact, while signed-literal unions never mask unary `void`.
        let sub_and_unary_regex = format!(
            concat!(
                "const d1 = a - b;\n",
                "const d2 = a - /{p}/;\n",
                "const d3 = (y as Foo) - /{p}/;\n",
                "const d4 = y as -1 - /{p}/;\n",
                "const d5 = {{ x: y as -1, r: void /{p}/ }};\n",
                "exports.ok = 1;\n",
            ),
            p = p400
        );
        assert!(structural_parse_within_limits(
            &sub_and_unary_regex,
            256,
            true,
            true
        ));
        assert!(structural_parse_within_limits(
            "const d1 = a - b; const d2 = a - /foo/; exports.ok = 1;\n",
            128,
            false,
            false
        ));
        assert!(crate::esm_static::scan_esm_static("sub_regex.ts", &sub_and_unary_regex).is_ok());

        // 11. Script-mode (`is_module = false`) concise-arrow async scope bounds across
        //     sibling conditional arms (`? ... : ...`) and nested parentheses/arrows.
        let async_consequent_then_script_await = format!(
            "const await = 8;\nconst r = cond ? async () => 1 : await / {deep_bang}1 / 2;\nexports.ok = 1;\n"
        );
        assert!(
            !structural_parse_within_limits(&async_consequent_then_script_await, 128, false, false),
            "async concise arrow in `?` arm must not leak into `:` arm in JS script"
        );
        assert!(
            !structural_parse_within_limits(&async_consequent_then_script_await, 256, true, false),
            "async concise arrow in `?` arm must not leak into `:` arm in TS script"
        );
        assert!(
            extract_cjs_named_exports(&async_consequent_then_script_await).is_empty(),
            "script-mode conditional alternate `await / ... / 2` must reject pre-parse"
        );

        let nested_cond_inside_consequent_arrow = format!(
            "const await = 8;\nconst r = cond1 ? async () => cond2 ? 1 : 2 : await / {deep_bang}1 / 2;\nexports.ok = 1;\n"
        );
        assert!(!structural_parse_within_limits(
            &nested_cond_inside_consequent_arrow,
            128,
            false,
            false
        ));
        assert!(extract_cjs_named_exports(&nested_cond_inside_consequent_arrow).is_empty());

        let sync_consequent_restores_async_fn = format!(
            concat!(
                "async function f() {{ return cond ? () => 1 : await /\\)/; }}\n",
                "async function g() {{ return cond ? () => 1 : await /{p}/; }}\n",
                "exports.ok = 1;\n",
            ),
            p = p400
        );
        assert!(structural_parse_within_limits(
            &sync_consequent_restores_async_fn,
            128,
            false,
            false
        ));
        assert!(export_parse_within_limits(
            &sync_consequent_restores_async_fn
        ));
        assert_eq!(
            extract_cjs_named_exports(&sync_consequent_restores_async_fn),
            vec!["ok".to_owned()]
        );

        let async_arrow_both_cond_arms = format!(
            concat!(
                "const f = async () => cond ? await /\\)/ : await /\\)/;\n",
                "const g = async () => cond ? await /{p}/ : await /{p}/;\n",
                "exports.ok = 1;\n",
            ),
            p = p400
        );
        assert!(structural_parse_within_limits(
            &async_arrow_both_cond_arms,
            128,
            false,
            false
        ));
        assert!(export_parse_within_limits(&async_arrow_both_cond_arms));
        assert_eq!(
            extract_cjs_named_exports(&async_arrow_both_cond_arms),
            vec!["ok".to_owned()]
        );

        let nested_paren_sync_arrow_in_async_arrow = format!(
            concat!(
                "const f = async () => (cond ? () => 1 : await /\\)/);\n",
                "const g = async () => (cond ? () => 1 : await /{p}/);\n",
                "exports.ok = 1;\n",
            ),
            p = p400
        );
        assert!(structural_parse_within_limits(
            &nested_paren_sync_arrow_in_async_arrow,
            128,
            false,
            false
        ));
        assert!(export_parse_within_limits(
            &nested_paren_sync_arrow_in_async_arrow
        ));
        assert_eq!(
            extract_cjs_named_exports(&nested_paren_sync_arrow_in_async_arrow),
            vec!["ok".to_owned()]
        );

        let gen_fn_sync_consequent = format!(
            concat!(
                "function* gen() {{ return cond ? () => 1 : yield /\\)/; }}\n",
                "function* gen2() {{ return cond ? () => 1 : yield /{p}/; }}\n",
                "exports.ok = 1;\n",
            ),
            p = p400
        );
        assert!(structural_parse_within_limits(
            &gen_fn_sync_consequent,
            128,
            false,
            false
        ));
        assert_eq!(
            extract_cjs_named_exports(&gen_fn_sync_consequent),
            vec!["ok".to_owned()]
        );

        let braced_sync_arrow_in_async_fn = format!(
            "async function f() {{ return cond ? () => {{ return 1; }} : await /{p400}/; }}\nexports.ok = 1;\n"
        );
        assert!(structural_parse_within_limits(
            &braced_sync_arrow_in_async_fn,
            128,
            false,
            false
        ));
        assert_eq!(
            extract_cjs_named_exports(&braced_sync_arrow_in_async_fn),
            vec!["ok".to_owned()]
        );

        let comma_sibling_after_async_arrow = format!(
            "const await = 8;\nconst f = async () => 1, g = await / {deep_bang}1 / 2;\nexports.ok = 1;\n"
        );
        assert!(!structural_parse_within_limits(
            &comma_sibling_after_async_arrow,
            128,
            false,
            false
        ));
        assert!(extract_cjs_named_exports(&comma_sibling_after_async_arrow).is_empty());

        let ts_fn_type_obj_inside_async_arrow = format!(
            "export const f = async () => cond ? y as () => {{ a: number }} : await /{p400}/;\n"
        );
        assert!(structural_parse_within_limits(
            &ts_fn_type_obj_inside_async_arrow,
            256,
            true,
            false
        ));
        assert!(
            crate::esm_static::scan_esm_static(
                "fn_type_obj.ts",
                &ts_fn_type_obj_inside_async_arrow
            )
            .is_ok()
        );
    }
}
