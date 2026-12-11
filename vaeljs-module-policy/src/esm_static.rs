//! Static import edges and top-level await for one ECMAScript module.
//!
//! `require(esm)` has to know the graph before evaluation. A scanner that skips
//! template literals, computed keys, or class `extends` lets a top-level
//! `await` start and queue a job. This walk uses the same parser as the
//! CommonJS export scan and reports every static edge plus whether the module
//! itself awaits at the top level.

use deno_ast::MediaType;
use deno_ast::ParseParams;
use deno_ast::parse_module;
use deno_ast::swc::ast::ArrowExpr;
use deno_ast::swc::ast::AutoAccessor;
use deno_ast::swc::ast::AwaitExpr;
use deno_ast::swc::ast::ClassMember;
use deno_ast::swc::ast::ClassProp;
use deno_ast::swc::ast::Constructor;
use deno_ast::swc::ast::Decl;
use deno_ast::swc::ast::Expr;
use deno_ast::swc::ast::ForOfStmt;
use deno_ast::swc::ast::Function;
use deno_ast::swc::ast::GetterProp;
use deno_ast::swc::ast::Lit;
use deno_ast::swc::ast::Module;
use deno_ast::swc::ast::ModuleDecl;
use deno_ast::swc::ast::ModuleItem;
use deno_ast::swc::ast::ObjectLit;
use deno_ast::swc::ast::OptChainBase;
use deno_ast::swc::ast::Pat;
use deno_ast::swc::ast::PrivateProp;
use deno_ast::swc::ast::Program;
use deno_ast::swc::ast::Prop;
use deno_ast::swc::ast::PropName;
use deno_ast::swc::ast::PropOrSpread;
use deno_ast::swc::ast::SetterProp;
use deno_ast::swc::ast::Stmt;
use deno_ast::swc::ast::Str;
use deno_ast::swc::ast::TsInterfaceDecl;
use deno_ast::swc::ast::TsType;
use deno_ast::swc::ast::TsTypeAliasDecl;
use deno_ast::swc::ast::TsTypeAnn;
use deno_ast::swc::ast::TsTypeParamDecl;
use deno_ast::swc::ast::TsTypeParamInstantiation;
use deno_ast::swc::ast::UsingDecl;
use swc_ecma_visit::Visit;
use swc_ecma_visit::VisitWith;

const MAX_ESM_JS_STRUCTURAL_DEPTH: usize = 128;
const MAX_ESM_TS_STRUCTURAL_DEPTH: usize = 256;
const MAX_WALK_VISITS: usize = 50_000;

/// One static `import` or `export ... from` edge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EsmStaticEdge {
    /// The module specifier, as written.
    pub specifier: String,
    /// `with` attribute pairs, in source order. Unknown keys are preserved so
    /// the caller can fail closed.
    pub attributes: Vec<(String, String)>,
}

/// Static shape of one module file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EsmStaticScan {
    /// Static import and re-export edges. Dynamic `import()` is not included.
    pub edges: Vec<EsmStaticEdge>,
    /// True when this file has a top-level `await`, including `` `${await y}` ``,
    /// `for await`, `class C extends (await B)`, and `obj[await k]`. Nested
    /// function and method bodies do not count.
    pub top_level_await: bool,
}

/// Parses `source` as a module and returns its static edges and top-level await.
///
/// `specifier` selects the media type (`.ts`, `.mts`, and `.vts` are TypeScript).
/// A parse error or structural/walk-budget failure is returned so the caller can
/// refuse the file instead of evaluating it. The function does not follow
/// imports and does not read files.
pub fn scan_esm_static(specifier: &str, source: &str) -> Result<EsmStaticScan, String> {
    let media_type = media_type_for(specifier);
    let is_ts = matches!(
        media_type,
        MediaType::TypeScript
            | MediaType::Mts
            | MediaType::Cts
            | MediaType::Tsx
            | MediaType::Dts
            | MediaType::Dmts
            | MediaType::Dcts
    );
    let max_chain = if is_ts {
        MAX_ESM_TS_STRUCTURAL_DEPTH
    } else {
        MAX_ESM_JS_STRUCTURAL_DEPTH
    };
    if !crate::cjs_exports::structural_parse_within_limits(source, max_chain, is_ts, true) {
        return Err("module source exceeds parser nesting or chain limit".to_owned());
    }
    let url = deno_ast::ModuleSpecifier::parse("file:///vaeljs-esm-static.js")
        .map_err(|err| err.to_string())?;
    let parsed = parse_module(ParseParams {
        specifier: url,
        text: source.into(),
        media_type,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    })
    .map_err(|err| err.to_string())?;
    let program = parsed.program();
    let Program::Module(module) = program.as_ref() else {
        return Err("require(esm) source is not a module".to_owned());
    };
    // Allow 2x structural depth for Visit wrapper calls (e.g. Stmt -> BlockStmt -> Stmt).
    let mut collector = EsmStaticCollector::new(max_chain.saturating_mul(2));
    collector.collect_module(module)?;
    Ok(EsmStaticScan {
        edges: collector.edges,
        top_level_await: collector.top_level_await,
    })
}

fn media_type_for(specifier: &str) -> MediaType {
    let path = specifier.split(['?', '#']).next().unwrap_or(specifier);
    let lower = path.rsplit('/').next().unwrap_or(path);
    if lower.ends_with(".ts")
        || lower.ends_with(".mts")
        || lower.ends_with(".cts")
        || lower.ends_with(".tsx")
        || lower.ends_with(".vts")
    {
        MediaType::TypeScript
    } else {
        MediaType::JavaScript
    }
}

fn push_edge(src: &Str, with: &Option<Box<ObjectLit>>, edges: &mut Vec<EsmStaticEdge>) {
    let Some(specifier) = src.value.as_str() else {
        return;
    };
    edges.push(EsmStaticEdge {
        specifier: specifier.to_owned(),
        attributes: attribute_pairs(with),
    });
}

/// Bounded AST collector for static import/export edges and top-level `await`.
///
/// Function, arrow, method, constructor, getter, setter bodies, and erased
/// TypeScript type subtrees are skipped. Enforces explicit `max_depth` and
/// [`MAX_WALK_VISITS`] budgets and fails closed with an error if either is
/// exceeded so top-level `await` cannot hide past a truncation point.
struct EsmStaticCollector {
    edges: Vec<EsmStaticEdge>,
    top_level_await: bool,
    depth: usize,
    max_depth: usize,
    visits: usize,
    aborted_reason: Option<&'static str>,
}

impl EsmStaticCollector {
    fn new(max_depth: usize) -> Self {
        Self {
            edges: Vec::new(),
            top_level_await: false,
            depth: 0,
            max_depth,
            visits: 0,
            aborted_reason: None,
        }
    }

    fn collect_module(&mut self, module: &Module) -> Result<(), String> {
        for item in &module.body {
            if let Some(reason) = self.aborted_reason {
                return Err(reason.to_owned());
            }
            if self.visits >= MAX_WALK_VISITS {
                return Err("module AST exceeds static analysis visit budget".to_owned());
            }
            if let ModuleItem::ModuleDecl(decl) = item {
                match decl {
                    ModuleDecl::Import(import) => {
                        push_edge(&import.src, &import.with, &mut self.edges);
                    }
                    ModuleDecl::ExportAll(export) => {
                        push_edge(&export.src, &export.with, &mut self.edges);
                    }
                    ModuleDecl::ExportNamed(export) => {
                        if let Some(src) = &export.src {
                            push_edge(src, &export.with, &mut self.edges);
                        }
                    }
                    ModuleDecl::ExportDecl(_)
                    | ModuleDecl::ExportDefaultDecl(_)
                    | ModuleDecl::ExportDefaultExpr(_)
                    | ModuleDecl::TsImportEquals(_)
                    | ModuleDecl::TsExportAssignment(_)
                    | ModuleDecl::TsNamespaceExport(_) => {}
                }
            }
            item.visit_with(self);
            if let Some(reason) = self.aborted_reason {
                return Err(reason.to_owned());
            }
        }
        Ok(())
    }

    fn enter(&mut self) -> bool {
        if self.aborted_reason.is_some() {
            return false;
        }
        if self.depth >= self.max_depth {
            self.aborted_reason = Some("module AST exceeds static analysis depth budget");
            return false;
        }
        if self.visits >= MAX_WALK_VISITS {
            self.aborted_reason = Some("module AST exceeds static analysis visit budget");
            return false;
        }
        self.depth += 1;
        self.visits += 1;
        true
    }

    fn exit(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

impl Visit for EsmStaticCollector {
    fn visit_module_item(&mut self, node: &ModuleItem) {
        if !self.enter() {
            return;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_stmt(&mut self, node: &Stmt) {
        if !self.enter() {
            return;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_decl(&mut self, node: &Decl) {
        if !self.enter() {
            return;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_expr(&mut self, node: &Expr) {
        if !self.enter() {
            return;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_pat(&mut self, node: &Pat) {
        if !self.enter() {
            return;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_class_member(&mut self, node: &ClassMember) {
        if !self.enter() {
            return;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_prop(&mut self, node: &Prop) {
        if !self.enter() {
            return;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_opt_chain_base(&mut self, node: &OptChainBase) {
        if !self.enter() {
            return;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_await_expr(&mut self, node: &AwaitExpr) {
        if !self.enter() {
            return;
        }
        self.top_level_await = true;
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_for_of_stmt(&mut self, node: &ForOfStmt) {
        if !self.enter() {
            return;
        }
        if node.is_await {
            self.top_level_await = true;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_using_decl(&mut self, node: &UsingDecl) {
        if !self.enter() {
            return;
        }
        if node.is_await {
            self.top_level_await = true;
        }
        node.visit_children_with(self);
        self.exit();
    }

    fn visit_function(&mut self, _node: &Function) {}

    fn visit_arrow_expr(&mut self, _node: &ArrowExpr) {}

    fn visit_constructor(&mut self, node: &Constructor) {
        if !self.enter() {
            return;
        }
        // The body and parameter defaults run at `new`. A computed key does not.
        node.key.visit_with(self);
        self.exit();
    }

    fn visit_getter_prop(&mut self, node: &GetterProp) {
        if !self.enter() {
            return;
        }
        node.key.visit_with(self);
        self.exit();
    }

    fn visit_setter_prop(&mut self, node: &SetterProp) {
        if !self.enter() {
            return;
        }
        node.key.visit_with(self);
        self.exit();
    }

    fn visit_class_prop(&mut self, node: &ClassProp) {
        if !self.enter() {
            return;
        }
        node.decorators.visit_with(self);
        node.key.visit_with(self);
        if node.is_static {
            node.value.visit_with(self);
        }
        self.exit();
    }

    fn visit_private_prop(&mut self, node: &PrivateProp) {
        if !self.enter() {
            return;
        }
        node.decorators.visit_with(self);
        if node.is_static {
            node.value.visit_with(self);
        }
        self.exit();
    }

    fn visit_auto_accessor(&mut self, node: &AutoAccessor) {
        if !self.enter() {
            return;
        }
        node.decorators.visit_with(self);
        node.key.visit_with(self);
        if node.is_static {
            node.value.visit_with(self);
        }
        self.exit();
    }

    fn visit_ts_type(&mut self, _node: &TsType) {}
    fn visit_ts_type_ann(&mut self, _node: &TsTypeAnn) {}
    fn visit_ts_interface_decl(&mut self, _node: &TsInterfaceDecl) {}
    fn visit_ts_type_alias_decl(&mut self, _node: &TsTypeAliasDecl) {}
    fn visit_ts_type_param_decl(&mut self, _node: &TsTypeParamDecl) {}
    fn visit_ts_type_param_instantiation(&mut self, _node: &TsTypeParamInstantiation) {}
}

fn attribute_pairs(with: &Option<Box<ObjectLit>>) -> Vec<(String, String)> {
    let Some(object) = with else {
        return Vec::new();
    };
    let mut pairs = Vec::new();
    for prop in &object.props {
        let PropOrSpread::Prop(prop) = prop else {
            pairs.push(("...".to_owned(), String::new()));
            continue;
        };
        let Prop::KeyValue(pair) = prop.as_ref() else {
            pairs.push(("method".to_owned(), String::new()));
            continue;
        };
        let Some(key) = prop_name(&pair.key) else {
            pairs.push(("?".to_owned(), String::new()));
            continue;
        };
        let value = match pair.value.as_ref() {
            deno_ast::swc::ast::Expr::Lit(Lit::Str(text)) => {
                text.value.as_str().unwrap_or("").to_owned()
            }
            _ => String::new(),
        };
        pairs.push((key, value));
    }
    pairs
}

fn prop_name(name: &PropName) -> Option<String> {
    match name {
        PropName::Ident(ident) => Some(ident.sym.to_string()),
        PropName::Str(text) => text.value.as_str().map(str::to_owned),
        PropName::Num(num) => Some(num.value.to_string()),
        PropName::BigInt(value) => Some(value.value.to_string()),
        PropName::Computed(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_literal_and_transitive_shape_are_visible() {
        let scan = scan_esm_static(
            "sync.mjs",
            "import './async.mjs';\nconst x = `${await 1}`;\nexport const ok = x;\n",
        )
        .expect("parse");
        assert!(scan.top_level_await);
        assert_eq!(scan.edges.len(), 1);
        assert_eq!(scan.edges[0].specifier, "./async.mjs");
    }

    #[test]
    fn nested_await_is_not_top_level_and_attributes_are_kept() {
        let scan = scan_esm_static(
            "data.mjs",
            "import data from './box.json' with { type: 'json' };\nexport function later() { return (async () => await 1)(); }\nexport const name = data.name;\n",
        )
        .expect("parse");
        assert!(!scan.top_level_await);
        assert_eq!(
            scan.edges[0].attributes,
            vec![("type".to_owned(), "json".to_owned())]
        );
    }

    #[test]
    fn for_await_at_top_level_is_reported() {
        let scan = scan_esm_static(
            "loop.mjs",
            "for await (const x of []) { void x; }\nexport const n = 1;\n",
        )
        .expect("parse");
        assert!(scan.top_level_await);
    }

    #[test]
    fn class_extends_computed_keys_and_assignment_targets_are_top_level() {
        for source in [
            "class C extends (await 0) {}\n",
            "class C { [await k]() {} }\n",
            "obj[await k];\n",
            "obj[await k] = 1;\n",
            "const x = `${await 1}`;\n",
            "class C { [await k] = 1 }\n",
            "const obj = { [await k]: 1 };\n",
            "const obj = { get [await k]() { return 1; } };\n",
            "const obj = { [await k]() {} };\n",
        ] {
            let scan = scan_esm_static("top.mjs", source).unwrap_or_else(|err| {
                panic!("parse `{source}`: {err}");
            });
            assert!(
                scan.top_level_await,
                "expected top-level await in `{source}`"
            );
        }
    }

    #[test]
    fn await_inside_functions_methods_and_arrows_is_not_top_level() {
        for source in [
            "async function f() { await 1; }\n",
            "class C { async m() { await 1; } }\n",
            "const fn = async () => await 1;\n",
            "const obj = { async m() { await 1; } };\n",
            "const obj = { get [k]() { return 1; }, set [k](v) { void v; } };\n",
        ] {
            let scan = scan_esm_static("nested.mjs", source).unwrap_or_else(|err| {
                panic!("parse `{source}`: {err}");
            });
            assert!(
                !scan.top_level_await,
                "nested await must not count in `{source}`"
            );
        }
    }

    #[test]
    fn pre_parse_rejects_postfix_numeric_and_mixed_chains_and_accepts_return_regex() {
        let hostile_cases = [
            (
                "postfix_calls",
                format!("import './a.mjs';\nf{};\n", "()".repeat(20_000)),
            ),
            (
                "postfix_args",
                format!("import './a.mjs';\nf{};\n", "(x)".repeat(20_000)),
            ),
            (
                "grouped_calls",
                format!("import './a.mjs';\n(f){};\n", "(x)".repeat(20_000)),
            ),
            (
                "computed_members",
                format!("import './a.mjs';\nf{};\n", "[x]".repeat(20_000)),
            ),
            (
                "double_dot_numeric",
                format!("import './a.mjs';\n1.{};\n", ".x".repeat(500)),
            ),
            (
                "mixed_postfix",
                format!(
                    "import './a.mjs';\n((f()[x])()[x]){};\n",
                    "()[x]".repeat(500)
                ),
            ),
            (
                "tagged_templates",
                format!("import './a.mjs';\nf{};\n", "`a`".repeat(500)),
            ),
            (
                "unary_chain",
                format!("import './a.mjs';\n{}x;\n", "!~".repeat(200)),
            ),
            (
                "ternary_chain",
                format!("import './a.mjs';\n{}x;\n", "a ? b : ".repeat(200)),
            ),
            (
                "arrow_chain",
                format!("import './a.mjs';\n{}x;\n", "a => ".repeat(200)),
            ),
        ];
        for (label, source) in hostile_cases {
            let err = scan_esm_static("hostile.mjs", &source)
                .expect_err(&format!("{label} must reject before parsing"));
            assert!(
                err.contains("nesting or chain limit"),
                "{label} unexpected error: {err}"
            );
        }

        // Valid `return /\(\(\(.../` passes screening in ESM as well as CJS.
        let valid_return_regex = format!(
            "export function f() {{ return /{}/; }}\nexport const ok = 1;\n",
            "\\(".repeat(400)
        );
        let scan = scan_esm_static("valid.mjs", &valid_return_regex)
            .expect("return regex literal must pass screening");
        assert!(!scan.top_level_await);

        // Large regex literals (400 escaped parens) after contextual `of`, `await`, `yield`,
        // async arrow/methods, and top-level ESM `await` pass screening.
        let p400 = "\\(".repeat(400);
        let large_contextual_regexes = format!(
            concat!(
                "for (const m of /{p400}/) {{ void m; }}\n",
                "for (const {{a}} of /{p400}/) {{ void a; }}\n",
                "async function a() {{ await /{p400}/; await /\\)/; }}\n",
                "const arr_async = async () => await /{p400}/;\n",
                "const obj_async = {{ async m() {{ await /{p400}/; }}, *g() {{ yield /{p400}/; }} }};\n",
                "class ClsAsync {{ async m() {{ await /{p400}/; }} *g() {{ yield /{p400}/; }} }}\n",
                "function* g() {{ yield /{p400}/; }}\n",
            ),
            p400 = p400,
        );
        let contextual_scan = scan_esm_static("loop.mjs", &large_contextual_regexes)
            .expect("400-paren contextual regexes must pass");
        assert!(!contextual_scan.top_level_await);

        let top_level_await_regex =
            format!("await /{p400}/;\nfor await (const x of /{p400}/) {{}}\n");
        let tla_scan = scan_esm_static("tla.mjs", &top_level_await_regex)
            .expect("top-level ESM await regex must pass");
        assert!(tla_scan.top_level_await);

        // Division after non-for-of `of`, non-generator `yield`, and `obj.await` rejects pre-parse.
        let deep_bang = "!".repeat(400);
        for (file, src) in [
            (
                "of_div.mjs",
                format!("let of = 8; export const r = of / {deep_bang}1 / 2;\n"),
            ),
            (
                "for_semi_of_div.mjs",
                format!("for (;; of / {deep_bang}1 / 2) {{}}\n"),
            ),
            (
                "yield_div.mjs",
                format!("const yield = 8; export const r = yield / {deep_bang}1 / 2;\n"),
            ),
            (
                "nested_sync_arrow_yield_div.mjs",
                format!(
                    "function* g() {{ const f = () => {{ const yield = 8; return yield / {deep_bang}1 / 2; }}; }}\n"
                ),
            ),
            (
                "obj_await_div.mjs",
                format!("export const r = obj.await / {deep_bang}1 / 2;\n"),
            ),
        ] {
            let err =
                scan_esm_static(file, &src).expect_err(&format!("{file} must reject pre-parse"));
            assert!(err.contains("nesting or chain limit"), "{file}: {err}");
        }
    }

    #[test]
    fn collector_enforces_visit_and_depth_budgets_and_accepts_real_ts() {
        // Representative TypeScript modules pass the structural and collector budgets.
        let webapp_main = r#"
            import { serve, type Server } from "vael:http";
            import { createApp } from "./app.ts";
            const app = await createApp();
            const server: Server = serve({}, app.router);
            await server.finished;
        "#;
        let main_scan = scan_esm_static("main.ts", webapp_main).expect("TS main.ts");
        assert!(main_scan.top_level_await);
        assert!(!main_scan.edges.is_empty());

        let webapp_app = r#"
            import type { Database } from "vael:db";
            import { createRouter, type ServeMux } from "vael:http";
            export interface AppOptions { db: Database; logSink?: (entry: string) => void; }
            export function createApp(options: AppOptions): { router: ServeMux } {
                return { router: createRouter() };
            }
        "#;
        let app_scan = scan_esm_static("app.ts", webapp_app).expect("TS app.ts");
        assert!(!app_scan.top_level_await);
        assert!(!app_scan.edges.is_empty());

        // TS file with `?:`, `: void`, non-null `!`, and generics passes with 256 limit.
        let ts_complex = format!(
            concat!(
                "interface Options {{ cb?: (x: string) => void; items?: Array<Record<string, number>> }}\n",
                "export function f(opts: Options): void {{ const s = opts.cb!; void s; return; }}\n",
                "export function g(): void {{ const r = /{}/; void r; }}\n",
            ),
            "\\(".repeat(400)
        );
        let ts_scan = scan_esm_static("mod.ts", &ts_complex).expect("complex TS passes");
        assert!(!ts_scan.top_level_await);

        // Flat AST exceeding MAX_WALK_VISITS (50_000) returns a clean error rather than
        // silently truncating top-level await.
        let mut many_stmts = String::new();
        for idx in 0..20_000 {
            many_stmts.push_str(&format!("const v{idx} = 1;\n"));
        }
        many_stmts.push_str("await 1;\n");
        let visit_err = scan_esm_static("wide.mjs", &many_stmts)
            .expect_err("visit budget exhaustion must fail closed");
        assert!(visit_err.contains("visit budget"), "{visit_err}");

        // Depth budget failure in EsmStaticCollector fails closed with an error.
        let deep = format!("{}await 1{};\n", "(".repeat(20), ")".repeat(20));
        let url = deno_ast::ModuleSpecifier::parse("file:///deep.mjs").unwrap();
        let parsed = parse_module(ParseParams {
            specifier: url,
            text: deep.into(),
            media_type: MediaType::JavaScript,
            capture_tokens: false,
            scope_analysis: false,
            maybe_syntax: None,
        })
        .unwrap();
        let program = parsed.program();
        let Program::Module(module) = program.as_ref() else {
            unreachable!();
        };
        let mut strict_collector = EsmStaticCollector::new(10);
        let depth_err = strict_collector
            .collect_module(module)
            .expect_err("collector depth budget exhaustion must fail closed");
        assert!(depth_err.contains("depth budget"), "{depth_err}");
    }

    #[test]
    fn esm_pre_parse_rejects_line_terminator_bypasses_class_heritage_and_ts_chains_and_accepts_ternary_regex()
     {
        let deep_expr = format!("{}1{}", "(".repeat(300), ")".repeat(300));
        for (label, sep) in [
            ("lf", "\n"),
            ("cr", "\r"),
            ("ls_2028", "\u{2028}"),
            ("ps_2029", "\u{2029}"),
        ] {
            let cmt = format!("// cmt{sep}{deep_expr};\n");
            let err = scan_esm_static("cmt.mjs", &cmt)
                .expect_err(&format!("line comment {label} must reject pre-parse"));
            assert!(
                err.contains("nesting or chain limit"),
                "{label} unexpected error: {err}"
            );

            let shebang = format!("#!/usr/bin/env node{sep}{deep_expr};\n");
            let err = scan_esm_static("shebang.mjs", &shebang)
                .expect_err(&format!("shebang {label} must reject pre-parse"));
            assert!(
                err.contains("nesting or chain limit"),
                "shebang {label} unexpected error: {err}"
            );
        }

        let pre_parse_rejects = [
            (
                "class_extends_single.mjs",
                format!(
                    "const C = {} null {};\n",
                    "class extends ".repeat(300),
                    " {}".repeat(300)
                ),
            ),
            (
                "class_extends_newline.mjs",
                format!(
                    "const C = {} null {};\n",
                    "class\n extends\n ".repeat(300),
                    " {}".repeat(300)
                ),
            ),
            (
                "as_single.ts",
                format!("export const x = y{};\n", " as T".repeat(300)),
            ),
            (
                "as_newline.ts",
                format!("export const x = y{};\n", " as\n T".repeat(300)),
            ),
            (
                "satisfies_single.ts",
                format!("export const x = y{};\n", " satisfies T".repeat(300)),
            ),
            (
                "satisfies_newline.ts",
                format!("export const x = y{};\n", " satisfies\n T".repeat(300)),
            ),
            (
                "keyof.ts",
                format!("export type T = {}X;\n", "keyof ".repeat(300)),
            ),
            (
                "readonly.ts",
                format!("export type T = {}X[];\n", "readonly ".repeat(300)),
            ),
            (
                "unique.ts",
                format!("export type T = {}symbol;\n", "unique ".repeat(300)),
            ),
            (
                "infer.ts",
                format!(
                    "export type T<A> = A extends {}Z ? 1 : 2;\n",
                    "infer U extends ".repeat(300)
                ),
            ),
            (
                "decorators.ts",
                format!("{}export class C {{}}\n", "@dec ".repeat(300)),
            ),
            (
                "as_generic_gt_div.ts",
                format!("export const x = y as Box<T> / {}x / y;\n", "!".repeat(400)),
            ),
            (
                "satisfies_generic_gt_div.ts",
                format!(
                    "export const x = y satisfies Box<T> / {}x / y;\n",
                    "!".repeat(400)
                ),
            ),
            (
                "generic_expr_gt_div.ts",
                format!("export const x = Foo<Bar> / {}x / y;\n", "!".repeat(400)),
            ),
            (
                "obj_as_void_div.ts",
                format!(
                    "export const z = {{ x: y as void / {}x / y }};\n",
                    "!".repeat(400)
                ),
            ),
            (
                "obj_as_union_void_div.ts",
                format!(
                    "export const z = {{ x: y as Foo | void / {}x / y }};\n",
                    "!".repeat(400)
                ),
            ),
            (
                "obj_satisfies_void_div.ts",
                format!(
                    "export const z = {{ x: y satisfies void / {}x / y }};\n",
                    "!".repeat(400)
                ),
            ),
            (
                "obj_satisfies_union_void_div.ts",
                format!(
                    "export const z = {{ x: y satisfies Foo | void / {}x / y }};\n",
                    "!".repeat(400)
                ),
            ),
            (
                "as_neg_lit_union_void_div.ts",
                format!("const x = y as -1 | void / {}x / y;\n", "!".repeat(400)),
            ),
            (
                "satisfies_neg_lit_union_void_div.ts",
                format!(
                    "const x = y satisfies -1 | void / {}x / y;\n",
                    "!".repeat(400)
                ),
            ),
            (
                "obj_as_union_neg_lit_void_div.ts",
                format!(
                    "const x = {{ a: y as Foo | -1 | void / {}x / y }};\n",
                    "!".repeat(400)
                ),
            ),
            (
                "as_neg_bigint_union_void_div.ts",
                format!("const x = y as -1n | void / {}x / y;\n", "!".repeat(400)),
            ),
            (
                "as_ident_div.mjs",
                format!(
                    "const as = 8; export const result = as / {}1 / 2;\n",
                    "!".repeat(400)
                ),
            ),
            (
                "as_ident_div.ts",
                format!(
                    "const as = 8; export const result = as / {}1 / 2;\n",
                    "!".repeat(400)
                ),
            ),
            (
                "keyof_ident_div.mjs",
                format!(
                    "const keyof = 8; export const result = keyof / {}1 / 2;\n",
                    "!".repeat(400)
                ),
            ),
            (
                "keyof_ident_div.ts",
                format!(
                    "const keyof = 8; export const result = keyof / {}1 / 2;\n",
                    "!".repeat(400)
                ),
            ),
            (
                "readonly_ident_div.ts",
                format!(
                    "const readonly = 8; export const result = readonly / {}1 / 2;\n",
                    "!".repeat(400)
                ),
            ),
            (
                "prop_return_div.mjs",
                format!("export const r = obj.return / {}1 / 2;\n", "!".repeat(400)),
            ),
            (
                "unicode_mid_labels.mjs",
                (0..300)
                    .map(|idx| format!("a\\u0062{idx}: "))
                    .collect::<String>()
                    + ";\n",
            ),
            (
                "unicode_start_labels.ts",
                (0..300)
                    .map(|idx| format!("\\u0061{idx}: "))
                    .collect::<String>()
                    + ";\n",
            ),
        ];

        for (file, source) in pre_parse_rejects {
            let err = scan_esm_static(file, &source)
                .expect_err(&format!("{file} must reject BEFORE SWC parses"));
            assert!(
                err.contains("nesting or chain limit"),
                "{file} must fail pre-parse (not post-parse collector), got: {err}"
            );
        }

        // Ternary `? /.../`, `return /.../`, `a > /.../`, `a < b && c > /.../`, and object
        // unary `void` pass `scan_esm_static` in both JS and TS.
        let p400 = "\\(".repeat(400);
        let ternary_regex = format!(
            concat!(
                "import './dep.mjs';\n",
                "const r = true ? /{p}/ : /x/;\n",
                "const g = a > /{p}/;\n",
                "const g2 = a < b && c > /{p}/;\n",
                "const z = {{ x: void 0, r: void /foo/ }};\n",
                "const z_large = {{ x: void 0, r: void /{p}/ }};\n",
                "function f() {{ return /{p}/; }}\n",
                "export const ok = 1;\n",
            ),
            p = p400,
        );
        for file in ["ternary.mjs", "ternary.ts"] {
            let scan = scan_esm_static(file, &ternary_regex)
                .unwrap_or_else(|err| panic!("{file} must pass: {err}"));
            assert!(!scan.top_level_await);
            assert_eq!(scan.edges.len(), 1);
        }

        // Wide flat switches pass; nested ternary inside `case` rejects pre-parse.
        let wide_switch_cases = format!(
            "switch(x){{ {} }}\nexport const ok = 1;\n",
            (0..300).map(|i| format!("case {i}: ")).collect::<String>()
        );
        assert!(scan_esm_static("switch_cases.mjs", &wide_switch_cases).is_ok());

        let wide_switch_default = format!(
            "switch(x){{ default: {} }}\nexport const ok = 1;\n",
            (0..300).map(|i| format!("case {i}: ")).collect::<String>()
        );
        assert!(scan_esm_static("switch_default.mjs", &wide_switch_default).is_ok());

        let deep_case_ternary =
            format!("switch(x){{ case {}1: break; }}\n", "a ? b : ".repeat(300));
        let switch_err = scan_esm_static("switch_deep_ternary.mjs", &deep_case_ternary)
            .expect_err("deep case ternary must reject pre-parse");
        assert!(
            switch_err.contains("nesting or chain limit"),
            "{switch_err}"
        );

        // Flat ASI JS & TS files with repeated contextual keywords on separate lines pass.
        for kw in ["as", "keyof", "satisfies", "readonly"] {
            let flat_asi = format!(
                "let {kw} = 1;\n{}export const ok = 1;\n",
                format!("{kw}\n").repeat(300)
            );
            for file in ["flat_kw.mjs", "flat_kw.ts"] {
                let res = scan_esm_static(file, &flat_asi)
                    .expect("flat ASI contextual keyword file must pass");
                assert!(!res.top_level_await);
            }
        }

        // Ordinary flat classes, `as`, `as const`, `satisfies`, `keyof`, and wide import lists pass.
        let mut flat_ts = String::from("import { ");
        for idx in 0..300 {
            flat_ts.push_str(&format!("a{idx} as b{idx}, "));
        }
        flat_ts.push_str("} from './mod.ts';\n");
        for idx in 0..300 {
            flat_ts.push_str(&format!(
                "export class C{idx} {{ m() {{ return {idx}; }} }}\nexport const v{idx} = b{idx} as const\nexport const s{idx} = v{idx} satisfies number;\n"
            ));
        }
        flat_ts.push_str("export type Keys = keyof Record<string, readonly number[]>;\n");
        let flat_scan = scan_esm_static("flat.ts", &flat_ts).expect("ordinary flat TS passes");
        assert_eq!(flat_scan.edges.len(), 1);
        assert!(!flat_scan.top_level_await);

        let async_ts_arrow = format!(
            "export const f = async <T>(x: T): Promise<void> => await /{}/;\n",
            "\\(".repeat(400)
        );
        let async_ts_scan =
            scan_esm_static("async_arrow.ts", &async_ts_arrow).expect("TS async arrow passes");
        assert!(!async_ts_scan.top_level_await);

        let ts_sub_regex = format!(
            "const d1 = a - b;\nconst d2 = a - /{p}/;\nexport const d3 = y as -1 - /{p}/;\n",
            p = p400
        );
        let ts_sub_scan =
            scan_esm_static("sub_regex.ts", &ts_sub_regex).expect("TS subtraction regex passes");
        assert!(!ts_sub_scan.top_level_await);

        for ty in ["-1", "Foo"] {
            let source = format!(r"const ok = y as {ty} > /\)/.source.length;");
            scan_esm_static("comparison.ts", &source).expect("TS comparison regex passes");
        }
    }
}
