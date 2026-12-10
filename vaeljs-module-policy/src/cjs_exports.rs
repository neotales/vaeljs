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

/// Renders the ESM facade that loads a confined CommonJS module.
///
/// `virtual_url` is escaped as a JavaScript string literal. Names that are not
/// valid export identifiers — including `"default"`, `"__vael_cjs_exports"`,
/// reserved words, and non-IdentifierNames — are skipped. The default export is
/// the live `module.exports` object. Named exports are snapshots.
pub fn render_cjs_facade(virtual_url: &str, named_exports: &[String]) -> String {
    let mut out = String::new();
    out.push_str("import { requireNpm } from \"vael-npm-cjs:runtime\";\n");
    out.push_str("const __vael_cjs_exports = requireNpm(");
    out.push_str(&js_string_literal(virtual_url));
    out.push_str(");\n");
    out.push_str("export default __vael_cjs_exports;\n");
    let mut seen = BTreeSet::new();
    for name in named_exports {
        if !seen.insert(name.as_str()) {
            continue;
        }
        if !is_facade_export_name(name) {
            continue;
        }
        out.push_str("export const ");
        out.push_str(name);
        out.push_str(" = __vael_cjs_exports.");
        out.push_str(name);
        out.push_str(";\n");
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

#[cfg(feature = "cjs-exports")]
const MAX_CJS_EXPORT_SOURCE_BYTES: usize = 2 * 1024 * 1024;
#[cfg(feature = "cjs-exports")]
const MAX_CJS_EXPORT_NESTING: usize = 256;

/// Cheap linear bound before `deno_ast` parses package bytes.
///
/// A deeply nested source can overflow the native stack inside the parser.
/// Exceeding the source-size or nesting cap returns the safe default (no named
/// exports, not ESM) instead of parsing.
#[cfg(feature = "cjs-exports")]
fn export_parse_within_limits(source: &str) -> bool {
    if source.len() > MAX_CJS_EXPORT_SOURCE_BYTES {
        return false;
    }
    let mut depth = 0usize;
    for byte in source.bytes() {
        match byte {
            b'(' | b'[' | b'{' => {
                depth += 1;
                if depth > MAX_CJS_EXPORT_NESTING {
                    return false;
                }
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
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
    match rest.find('\n') {
        Some(idx) => &rest[idx + 1..],
        None => "",
    }
}

#[cfg(feature = "cjs-exports")]
mod lex {
    use std::collections::BTreeSet;

    use deno_ast::MediaType;
    use deno_ast::ParseParams;
    use deno_ast::parse_module;
    use deno_ast::parse_script;
    use std::collections::BTreeMap;

    use deno_ast::swc::ast::AssignTarget;
    use deno_ast::swc::ast::CallExpr;
    use deno_ast::swc::ast::Callee;
    use deno_ast::swc::ast::Decl;
    use deno_ast::swc::ast::Expr;
    use deno_ast::swc::ast::Lit;
    use deno_ast::swc::ast::MemberExpr;
    use deno_ast::swc::ast::MemberProp;
    use deno_ast::swc::ast::ModuleDecl;
    use deno_ast::swc::ast::ModuleItem;
    use deno_ast::swc::ast::ObjectLit;
    use deno_ast::swc::ast::Pat;
    use deno_ast::swc::ast::Program;
    use deno_ast::swc::ast::Prop;
    use deno_ast::swc::ast::PropName;
    use deno_ast::swc::ast::PropOrSpread;
    use deno_ast::swc::ast::SimpleAssignTarget;
    use deno_ast::swc::ast::Stmt;

    use super::{is_facade_export_name, strip_bom_and_shebang};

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
        let mut names = BTreeSet::new();
        let mut reexports = Vec::new();
        let mut seen_reexports = BTreeSet::new();
        let mut aliases = std::collections::BTreeMap::new();
        for stmt in stmts {
            collect_stmt(
                stmt,
                &mut names,
                &mut reexports,
                &mut seen_reexports,
                &mut aliases,
            );
        }
        CjsExportScan {
            names: names.into_iter().collect(),
            reexports,
        }
    }

    /// Maximum re-export chain depth followed by [`named_exports_following`].
    pub const CJS_REEXPORT_MAX_DEPTH: usize = 16;
    /// Maximum files visited by [`named_exports_following`], including the root.
    pub const CJS_REEXPORT_MAX_FILES: usize = 64;

    /// Names from `root_source` plus relative CJS re-exports `load_child` can open.
    ///
    /// `load_child(parent_key, specifier)` returns the child key and UTF-8 source.
    /// A miss, a cycle, or either cap stops that branch. The walk does not fail
    /// the caller: a file that does not parse contributes no names.
    pub fn named_exports_following(
        root_key: &str,
        root_source: &str,
        mut load_child: impl FnMut(&str, &str) -> Option<(String, String)>,
    ) -> Vec<String> {
        let mut names = BTreeSet::new();
        let mut seen = BTreeSet::new();
        seen.insert(root_key.to_owned());
        let mut files = 1usize;
        let mut stack = vec![(root_key.to_owned(), root_source.to_owned(), 0usize)];
        while let Some((key, source, depth)) = stack.pop() {
            let scan = scan_cjs_exports(&source);
            names.extend(scan.names);
            if depth >= CJS_REEXPORT_MAX_DEPTH || files >= CJS_REEXPORT_MAX_FILES {
                continue;
            }
            for spec in scan.reexports {
                let Some((child_key, child_source)) = load_child(&key, &spec) else {
                    continue;
                };
                if !seen.insert(child_key.clone()) {
                    continue;
                }
                files += 1;
                if files > CJS_REEXPORT_MAX_FILES {
                    break;
                }
                stack.push((child_key, child_source, depth + 1));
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
        if !super::export_parse_within_limits(source) {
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

    fn collect_stmt(
        stmt: &Stmt,
        names: &mut BTreeSet<String>,
        reexports: &mut Vec<String>,
        seen_reexports: &mut BTreeSet<String>,
        aliases: &mut BTreeMap<String, String>,
    ) {
        match stmt {
            Stmt::Expr(expr_stmt) => {
                collect_expr(
                    expr_stmt.expr.as_ref(),
                    names,
                    reexports,
                    seen_reexports,
                    aliases,
                );
            }
            Stmt::Decl(Decl::Var(var)) => {
                for declarator in &var.decls {
                    if let Some(init) = &declarator.init {
                        if let (Some(binding), Some(spec)) = (
                            binding_ident(&declarator.name),
                            require_specifier(init.as_ref()),
                        ) && is_relative_reexport(spec)
                        {
                            aliases.insert(binding, spec.to_owned());
                        }
                        collect_expr(init.as_ref(), names, reexports, seen_reexports, aliases);
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_expr(
        expr: &Expr,
        names: &mut BTreeSet<String>,
        reexports: &mut Vec<String>,
        seen_reexports: &mut BTreeSet<String>,
        aliases: &mut BTreeMap<String, String>,
    ) {
        match unwrap_paren(expr) {
            Expr::Seq(seq) => {
                for item in &seq.exprs {
                    collect_expr(item.as_ref(), names, reexports, seen_reexports, aliases);
                }
            }
            Expr::Unary(unary) => {
                collect_expr(
                    unary.arg.as_ref(),
                    names,
                    reexports,
                    seen_reexports,
                    aliases,
                );
            }
            Expr::Assign(assign) => {
                collect_assignment(&assign.left, assign.right.as_ref(), names);
                collect_expr(
                    assign.right.as_ref(),
                    names,
                    reexports,
                    seen_reexports,
                    aliases,
                );
            }
            Expr::Call(call) => collect_call(call, names, reexports, seen_reexports, aliases),
            _ => {}
        }
    }

    fn collect_call(
        call: &CallExpr,
        names: &mut BTreeSet<String>,
        reexports: &mut Vec<String>,
        seen_reexports: &mut BTreeSet<String>,
        aliases: &mut BTreeMap<String, String>,
    ) {
        collect_define_property(call, names);
        collect_define_properties(call, names);
        collect_assign_or_export_helper(call, names, reexports, seen_reexports, aliases);
        walk_umd_factory(call, names, reexports, seen_reexports);
    }

    fn collect_assignment(target: &AssignTarget, right: &Expr, names: &mut BTreeSet<String>) {
        let Some(member) = assign_member(target) else {
            return;
        };
        if let Some(key) = export_property_key(member) {
            consider(names, &key);
            return;
        }
        if is_module_exports(member)
            && let Expr::Object(object) = unwrap_paren(right)
        {
            collect_object_keys(object, names);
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

    fn collect_object_keys(object: &ObjectLit, names: &mut BTreeSet<String>) {
        for prop in &object.props {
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

    fn collect_define_property(call: &deno_ast::swc::ast::CallExpr, names: &mut BTreeSet<String>) {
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
        let target_expr = unwrap_paren(target.expr.as_ref());
        if !is_exports_ident(target_expr) && !is_module_exports_expr(target_expr) {
            return;
        }
        let Expr::Lit(Lit::Str(text)) = unwrap_paren(key_arg.expr.as_ref()) else {
            return;
        };
        if let Some(key) = text.value.as_str() {
            consider(names, key);
        }
    }

    fn collect_define_properties(call: &CallExpr, names: &mut BTreeSet<String>) {
        let Some(target) = exports_method_target(call, "Object", "defineProperties") else {
            return;
        };
        let Some(desc) = call.args.get(1) else {
            return;
        };
        if target.spread.is_some()
            || desc.spread.is_some()
            || !is_exports_target(target.expr.as_ref())
        {
            return;
        }
        let Expr::Object(object) = unwrap_paren(desc.expr.as_ref()) else {
            return;
        };
        collect_object_keys(object, names);
    }

    fn collect_assign_or_export_helper(
        call: &CallExpr,
        names: &mut BTreeSet<String>,
        reexports: &mut Vec<String>,
        seen_reexports: &mut BTreeSet<String>,
        aliases: &BTreeMap<String, String>,
    ) {
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        let callee = unwrap_paren(callee.as_ref());
        if is_member_call(callee, "Object", "assign") {
            let Some(target) = call.args.first() else {
                return;
            };
            if target.spread.is_some() || !is_exports_target(target.expr.as_ref()) {
                return;
            }
            for arg in call.args.iter().skip(1) {
                if arg.spread.is_some() {
                    continue;
                }
                note_require_reexport(arg.expr.as_ref(), reexports, seen_reexports, aliases);
                if let Expr::Object(object) = unwrap_paren(arg.expr.as_ref()) {
                    collect_object_keys(object, names);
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
        if is_exports_target(first.expr.as_ref()) {
            if let Some(second) = call.args.get(1)
                && second.spread.is_none()
                && let Expr::Object(object) = unwrap_paren(second.expr.as_ref())
            {
                collect_object_keys(object, names);
            }
            return;
        }
        note_require_reexport(first.expr.as_ref(), reexports, seen_reexports, aliases);
    }

    /// Walks a UMD factory whose parameter is named `exports`.
    ///
    /// `(function (global, factory) { factory(exports) })(this, function (exports) { ... })`
    /// and `(function (exports) { exports.md5 = md5 })(module.exports)` both hide
    /// the assignments inside a function the top-level walk would otherwise skip.
    fn walk_umd_factory(
        call: &CallExpr,
        names: &mut BTreeSet<String>,
        reexports: &mut Vec<String>,
        seen_reexports: &mut BTreeSet<String>,
    ) {
        let Callee::Expr(callee) = &call.callee else {
            return;
        };
        let callee = unwrap_paren(callee.as_ref());
        if !matches!(callee, Expr::Fn(_)) {
            return;
        }
        if let Some(body) = fn_exports_body(callee)
            && call
                .args
                .iter()
                .any(|arg| arg.spread.is_none() && is_exports_target(arg.expr.as_ref()))
        {
            walk_body(body, names, reexports, seen_reexports);
        }
        for (index, arg) in call.args.iter().enumerate() {
            if arg.spread.is_some() {
                continue;
            }
            let Some(body) = fn_exports_body(unwrap_paren(arg.expr.as_ref())) else {
                continue;
            };
            // An argument factory is an export site only when this call passes
            // `exports` into it, or the callee body invokes that parameter with
            // `exports` / `module.exports`. A bare
            // `(function () {})(function (exports) { exports.notExported = 1 })`
            // is not an export.
            if callee_invokes_arg_with_exports(callee, index) {
                walk_body(body, names, reexports, seen_reexports);
            }
        }
    }

    fn callee_invokes_arg_with_exports(callee: &Expr, index: usize) -> bool {
        let Expr::Fn(fn_expr) = unwrap_paren(callee) else {
            return false;
        };
        let Some(param) = fn_expr.function.params.get(index) else {
            return false;
        };
        let Pat::Ident(ident) = &param.pat else {
            return false;
        };
        let Some(body) = &fn_expr.function.body else {
            return false;
        };
        stmts_call_with_exports(&body.stmts, ident.id.sym.as_str())
    }

    fn stmts_call_with_exports(stmts: &[Stmt], name: &str) -> bool {
        stmts.iter().any(|stmt| stmt_calls_with_exports(stmt, name))
    }

    fn stmt_calls_with_exports(stmt: &Stmt, name: &str) -> bool {
        match stmt {
            Stmt::Expr(expr) => expr_calls_with_exports(expr.expr.as_ref(), name),
            Stmt::Block(block) => stmts_call_with_exports(&block.stmts, name),
            Stmt::If(stmt) => {
                expr_calls_with_exports(&stmt.test, name)
                    || stmt_calls_with_exports(&stmt.cons, name)
                    || stmt
                        .alt
                        .as_ref()
                        .is_some_and(|alt| stmt_calls_with_exports(alt, name))
            }
            Stmt::Return(stmt) => stmt
                .arg
                .as_ref()
                .is_some_and(|arg| expr_calls_with_exports(arg, name)),
            _ => false,
        }
    }

    fn expr_calls_with_exports(expr: &Expr, name: &str) -> bool {
        match unwrap_paren(expr) {
            Expr::Call(call) => {
                call_passes_exports(call, name)
                    || call
                        .args
                        .iter()
                        .any(|arg| expr_calls_with_exports(arg.expr.as_ref(), name))
            }
            Expr::Cond(cond) => {
                expr_calls_with_exports(&cond.test, name)
                    || expr_calls_with_exports(&cond.cons, name)
                    || expr_calls_with_exports(&cond.alt, name)
            }
            Expr::Bin(bin) => {
                expr_calls_with_exports(&bin.left, name)
                    || expr_calls_with_exports(&bin.right, name)
            }
            Expr::Seq(seq) => seq
                .exprs
                .iter()
                .any(|item| expr_calls_with_exports(item, name)),
            Expr::Unary(unary) => expr_calls_with_exports(&unary.arg, name),
            Expr::Assign(assign) => expr_calls_with_exports(&assign.right, name),
            Expr::Paren(paren) => expr_calls_with_exports(&paren.expr, name),
            _ => false,
        }
    }

    fn call_passes_exports(call: &CallExpr, name: &str) -> bool {
        let Callee::Expr(callee) = &call.callee else {
            return false;
        };
        if !is_ident(unwrap_paren(callee.as_ref()), name) {
            return false;
        }
        call.args
            .iter()
            .any(|arg| arg.spread.is_none() && is_exports_target(arg.expr.as_ref()))
    }

    fn walk_body(
        stmts: &[Stmt],
        names: &mut BTreeSet<String>,
        reexports: &mut Vec<String>,
        seen_reexports: &mut BTreeSet<String>,
    ) {
        let mut aliases = BTreeMap::new();
        for stmt in stmts {
            collect_stmt(stmt, names, reexports, seen_reexports, &mut aliases);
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

    fn note_require_reexport(
        expr: &Expr,
        reexports: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
        aliases: &BTreeMap<String, String>,
    ) {
        let spec = require_specifier(expr).or_else(|| {
            let Expr::Ident(ident) = unwrap_paren(expr) else {
                return None;
            };
            aliases.get(ident.sym.as_str()).map(String::as_str)
        });
        let Some(spec) = spec else {
            return;
        };
        if is_relative_reexport(spec) && seen.insert(spec.to_owned()) {
            reexports.push(spec.to_owned());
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
        while let Expr::Paren(paren) = current {
            current = paren.expr.as_ref();
        }
        current
    }
}

#[cfg(feature = "cjs-exports")]
pub use lex::{
    CJS_REEXPORT_MAX_DEPTH, CJS_REEXPORT_MAX_FILES, CjsExportScan, extract_cjs_named_exports,
    looks_like_esm_syntax, named_exports_following, scan_cjs_exports,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_one_bom_and_one_shebang_line() {
        assert_eq!(
            strip_bom_and_shebang("\u{feff}#!/usr/bin/env node\nexports.x = 1;\n"),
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
                "class".to_owned(),
                "foo-bar".to_owned(),
                "123bad".to_owned(),
                "chunk".to_owned(),
            ],
        );
        assert!(rendered.starts_with("import { requireNpm } from \"vael-npm-cjs:runtime\";\n"));
        assert!(rendered.contains(
            "requireNpm(\"npm://registry.npmjs.org/pkg/1.0.0/0/a\\\"b\\\\c\\n\\u2028\")"
        ));
        assert!(rendered.contains("export default __vael_cjs_exports;\n"));
        assert!(rendered.contains("export const add = __vael_cjs_exports.add;\n"));
        assert!(rendered.contains("export const chunk = __vael_cjs_exports.chunk;\n"));
        assert!(!rendered.contains("export const default"));
        assert!(!rendered.contains("export const class"));
        assert!(!rendered.contains("export const __vael_cjs_exports ="));
        assert!(!rendered.contains("foo-bar"));
        assert!(!rendered.contains("123bad"));
        assert_eq!(rendered.matches("export const add ").count(), 1);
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
        assert_eq!(
            extract_cjs_named_exports(source),
            vec![
                "also".to_owned(),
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
}
