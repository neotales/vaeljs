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
use deno_ast::swc::ast::ClassProp;
use deno_ast::swc::ast::Constructor;
use deno_ast::swc::ast::ForOfStmt;
use deno_ast::swc::ast::Function;
use deno_ast::swc::ast::GetterProp;
use deno_ast::swc::ast::Lit;
use deno_ast::swc::ast::Module;
use deno_ast::swc::ast::ModuleDecl;
use deno_ast::swc::ast::ModuleItem;
use deno_ast::swc::ast::ObjectLit;
use deno_ast::swc::ast::PrivateProp;
use deno_ast::swc::ast::Program;
use deno_ast::swc::ast::Prop;
use deno_ast::swc::ast::PropName;
use deno_ast::swc::ast::PropOrSpread;
use deno_ast::swc::ast::SetterProp;
use deno_ast::swc::ast::Str;
use deno_ast::swc::ast::UsingDecl;
use swc_ecma_visit::Visit;
use swc_ecma_visit::VisitWith;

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
/// A parse error is returned so the caller can refuse the file instead of
/// evaluating it. The function does not follow imports and does not read files.
pub fn scan_esm_static(specifier: &str, source: &str) -> Result<EsmStaticScan, String> {
    let media_type = media_type_for(specifier);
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
    let mut edges = Vec::new();
    collect_edges(module, &mut edges);
    let mut await_scan = TopLevelAwait::default();
    module.visit_with(&mut await_scan);
    Ok(EsmStaticScan {
        edges,
        top_level_await: await_scan.found,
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

fn collect_edges(module: &Module, edges: &mut Vec<EsmStaticEdge>) {
    for item in &module.body {
        let ModuleItem::ModuleDecl(decl) = item else {
            continue;
        };
        match decl {
            ModuleDecl::Import(import) => push_edge(&import.src, &import.with, edges),
            ModuleDecl::ExportAll(export) => push_edge(&export.src, &export.with, edges),
            ModuleDecl::ExportNamed(export) => {
                if let Some(src) = &export.src {
                    push_edge(src, &export.with, edges);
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

/// Top-level `await` that runs while the module body evaluates.
///
/// Function, arrow, method, constructor, getter, and setter bodies are skipped.
/// Class `extends`, computed keys, static field initializers, static blocks,
/// member expressions, assignment targets, patterns, and template expressions
/// are not: those run at class-definition or statement time. Instance field
/// initializers run when the instance is constructed, so they are not top-level
/// await. `await` inside a static block is a syntax error in JavaScript; if the
/// parser still produces one, it is reported.
#[derive(Default)]
struct TopLevelAwait {
    found: bool,
}

impl Visit for TopLevelAwait {
    fn visit_await_expr(&mut self, node: &AwaitExpr) {
        self.found = true;
        node.visit_children_with(self);
    }

    fn visit_for_of_stmt(&mut self, node: &ForOfStmt) {
        if node.is_await {
            self.found = true;
        }
        node.visit_children_with(self);
    }

    fn visit_using_decl(&mut self, node: &UsingDecl) {
        if node.is_await {
            self.found = true;
        }
        node.visit_children_with(self);
    }

    fn visit_function(&mut self, _node: &Function) {}

    fn visit_arrow_expr(&mut self, _node: &ArrowExpr) {}

    fn visit_constructor(&mut self, node: &Constructor) {
        // The body and parameter defaults run at `new`. A computed key does not.
        node.key.visit_with(self);
    }

    fn visit_getter_prop(&mut self, node: &GetterProp) {
        node.key.visit_with(self);
    }

    fn visit_setter_prop(&mut self, node: &SetterProp) {
        node.key.visit_with(self);
    }

    fn visit_class_prop(&mut self, node: &ClassProp) {
        node.decorators.visit_with(self);
        node.key.visit_with(self);
        if node.is_static {
            node.value.visit_with(self);
        }
    }

    fn visit_private_prop(&mut self, node: &PrivateProp) {
        node.decorators.visit_with(self);
        if node.is_static {
            node.value.visit_with(self);
        }
    }

    fn visit_auto_accessor(&mut self, node: &AutoAccessor) {
        node.decorators.visit_with(self);
        node.key.visit_with(self);
        if node.is_static {
            node.value.visit_with(self);
        }
    }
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
}
