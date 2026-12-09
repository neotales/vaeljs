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
    use deno_ast::swc::ast::AssignTarget;
    use deno_ast::swc::ast::Callee;
    use deno_ast::swc::ast::Decl;
    use deno_ast::swc::ast::Expr;
    use deno_ast::swc::ast::Lit;
    use deno_ast::swc::ast::MemberExpr;
    use deno_ast::swc::ast::MemberProp;
    use deno_ast::swc::ast::ModuleDecl;
    use deno_ast::swc::ast::ModuleItem;
    use deno_ast::swc::ast::ObjectLit;
    use deno_ast::swc::ast::Program;
    use deno_ast::swc::ast::Prop;
    use deno_ast::swc::ast::PropName;
    use deno_ast::swc::ast::PropOrSpread;
    use deno_ast::swc::ast::SimpleAssignTarget;
    use deno_ast::swc::ast::Stmt;

    use super::{is_facade_export_name, strip_bom_and_shebang};

    /// Collects static top-level CommonJS export names.
    ///
    /// The source is wrapped as a function so `return` is legal, then parsed
    /// with `deno_ast::parse_script`. Only the wrapper function's statement
    /// list is walked. Nested functions, arrows, and methods are not entered.
    /// A parse failure returns an empty list; evaluation still reports the
    /// syntax error.
    pub fn extract_cjs_named_exports(source: &str) -> Vec<String> {
        if !super::export_parse_within_limits(source) {
            return Vec::new();
        }
        let cleaned = strip_bom_and_shebang(source);
        let wrapped = format!(
            "(function(exports, require, module, __filename, __dirname) {{\n{cleaned}\n}});"
        );
        let Ok(specifier) = deno_ast::ModuleSpecifier::parse("file:///vaeljs-cjs-exports.js")
        else {
            return Vec::new();
        };
        let Ok(parsed) = parse_script(ParseParams {
            specifier,
            text: wrapped.into(),
            media_type: MediaType::JavaScript,
            capture_tokens: false,
            scope_analysis: false,
            maybe_syntax: None,
        }) else {
            return Vec::new();
        };
        let program = parsed.program();
        let Program::Script(script) = program.as_ref() else {
            return Vec::new();
        };
        let Some(stmts) = wrapper_stmts(script) else {
            return Vec::new();
        };
        let mut names = BTreeSet::new();
        for stmt in stmts {
            collect_stmt(stmt, &mut names);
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

    fn collect_stmt(stmt: &Stmt, names: &mut BTreeSet<String>) {
        match stmt {
            Stmt::Expr(expr_stmt) => collect_expr(expr_stmt.expr.as_ref(), names),
            Stmt::Decl(Decl::Var(var)) => {
                for declarator in &var.decls {
                    if let Some(init) = &declarator.init {
                        collect_expr(init.as_ref(), names);
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_expr(expr: &Expr, names: &mut BTreeSet<String>) {
        match unwrap_paren(expr) {
            Expr::Seq(seq) => {
                for item in &seq.exprs {
                    collect_expr(item.as_ref(), names);
                }
            }
            Expr::Unary(unary) => collect_expr(unary.arg.as_ref(), names),
            Expr::Assign(assign) => {
                collect_assignment(&assign.left, assign.right.as_ref(), names);
                collect_expr(assign.right.as_ref(), names);
            }
            Expr::Call(call) => collect_define_property(call, names),
            _ => {}
        }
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
pub use lex::{extract_cjs_named_exports, looks_like_esm_syntax};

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
    fn deeply_nested_source_does_not_parse() {
        let nested = format!("{}{}", "(".repeat(1000), ")".repeat(1000));
        assert!(extract_cjs_named_exports(&nested).is_empty());
        assert!(!looks_like_esm_syntax(&nested));
    }
}
