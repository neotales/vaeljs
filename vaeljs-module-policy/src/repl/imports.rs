//! Static import collection for REPL turns.
//!
//! Static `import` declarations are lowered into a sequential prologue of
//! dynamic `import()` calls inside the turn's factory. The original import
//! statement becomes an empty statement; named and default imports are live
//! namespace reads, and namespace imports keep a native `const` binding.

use std::collections::HashSet;

use deno_ast::SourceRangedForSpanned;
use deno_ast::swc::ast::Expr;
use deno_ast::swc::ast::ImportDecl;
use deno_ast::swc::ast::ImportPhase;
use deno_ast::swc::ast::ImportSpecifier;
use deno_ast::swc::ast::Lit;
use deno_ast::swc::ast::ModuleDecl;
use deno_ast::swc::ast::ModuleExportName;
use deno_ast::swc::ast::ModuleItem;
use deno_ast::swc::ast::ObjectLit;
use deno_ast::swc::ast::Prop;
use deno_ast::swc::ast::PropName;
use deno_ast::swc::ast::PropOrSpread;

use super::Diagnostic;
use super::REPL_UNSUPPORTED;
use crate::cjs_exports::js_string_literal;

/// One local binding introduced by a static import.
#[derive(Clone, Debug)]
pub(crate) enum ImportBindingSpec {
    Default {
        local: deno_ast::swc::ast::Ident,
        local_name: String,
    },
    Namespace {
        local: deno_ast::swc::ast::Ident,
        local_name: String,
    },
    Named {
        local: deno_ast::swc::ast::Ident,
        local_name: String,
        export_name: String,
    },
}

impl ImportBindingSpec {
    pub(crate) fn local_id(&self) -> deno_ast::swc::ast::Id {
        match self {
            Self::Default { local, .. }
            | Self::Namespace { local, .. }
            | Self::Named { local, .. } => (local.sym.clone(), local.ctxt),
        }
    }
}

/// One static import statement in source order.
#[derive(Clone, Debug)]
pub(crate) struct ImportRecord {
    /// Byte span of the original import statement.
    pub start: usize,
    pub end: usize,
    /// Module specifier as written.
    pub specifier: String,
    /// Attribute pairs in source order.
    pub attrs: Vec<(String, String)>,
    /// Bindings introduced by this import.
    pub bindings: Vec<ImportBindingSpec>,
}

/// Collects static imports from the resolver-processed module.
pub(crate) fn collect_imports(
    module: &deno_ast::swc::ast::Module,
) -> Result<Vec<ImportRecord>, Diagnostic> {
    let mut records = Vec::new();
    for item in &module.body {
        let ModuleItem::ModuleDecl(ModuleDecl::Import(import)) = item else {
            continue;
        };
        if import.type_only {
            continue;
        }
        if let Some(record) = lower_import(import)? {
            records.push(record);
        }
    }
    Ok(records)
}

fn lower_import(import: &ImportDecl) -> Result<Option<ImportRecord>, Diagnostic> {
    if import.phase != ImportPhase::Evaluation {
        return Err(Diagnostic::new(
            REPL_UNSUPPORTED,
            "import source/defer phases are not supported in the shell",
        ));
    }
    let specifier = import
        .src
        .value
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            Diagnostic::new(
                REPL_UNSUPPORTED,
                "the import specifier is not representable as UTF-8",
            )
        })?;
    let attrs = match &import.with {
        Some(with) => parse_attrs(with)?,
        None => Vec::new(),
    };
    let mut bindings = Vec::new();
    for specifier in &import.specifiers {
        if specifier.is_type_only() {
            continue;
        }
        match specifier {
            ImportSpecifier::Default(default) => bindings.push(ImportBindingSpec::Default {
                local: default.local.clone(),
                local_name: default.local.sym.to_string(),
            }),
            ImportSpecifier::Namespace(namespace) => bindings.push(ImportBindingSpec::Namespace {
                local: namespace.local.clone(),
                local_name: namespace.local.sym.to_string(),
            }),
            ImportSpecifier::Named(named) => {
                let export_name = match &named.imported {
                    Some(ModuleExportName::Ident(ident)) => ident.sym.to_string(),
                    Some(ModuleExportName::Str(str_lit)) => str_lit
                        .value
                        .as_str()
                        .map(ToOwned::to_owned)
                        .ok_or_else(|| {
                            Diagnostic::new(
                                REPL_UNSUPPORTED,
                                "the imported export name is not representable as UTF-8",
                            )
                        })?,
                    None => named.local.sym.to_string(),
                };
                if let Some(ModuleExportName::Str(str_lit)) = &named.imported
                    && str_lit.value.as_str().is_none()
                {
                    return Err(Diagnostic::new(
                        REPL_UNSUPPORTED,
                        "the imported export name is not representable as UTF-8",
                    ));
                }
                bindings.push(ImportBindingSpec::Named {
                    local: named.local.clone(),
                    local_name: named.local.sym.to_string(),
                    export_name,
                });
            }
        }
    }
    Ok(Some(ImportRecord {
        start: import
            .start()
            .as_byte_index(deno_ast::StartSourcePos::START_SOURCE_POS),
        end: import
            .end()
            .as_byte_index(deno_ast::StartSourcePos::START_SOURCE_POS),
        specifier,
        attrs,
        bindings,
    }))
}

fn parse_attrs(object: &ObjectLit) -> Result<Vec<(String, String)>, Diagnostic> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for prop in &object.props {
        let PropOrSpread::Prop(prop) = prop else {
            return Err(Diagnostic::new(
                REPL_UNSUPPORTED,
                "import attributes cannot contain a spread",
            ));
        };
        let Prop::KeyValue(key_value) = &**prop else {
            return Err(Diagnostic::new(
                REPL_UNSUPPORTED,
                "import attributes must be string key/value pairs",
            ));
        };
        let key =
            match &key_value.key {
                PropName::Ident(ident) => ident.sym.to_string(),
                PropName::Str(str_lit) => str_lit
                    .value
                    .as_str()
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| {
                        Diagnostic::new(
                            REPL_UNSUPPORTED,
                            "an import attribute key is not representable as UTF-8",
                        )
                    })?,
                _ => {
                    return Err(Diagnostic::new(
                        REPL_UNSUPPORTED,
                        "import attribute keys must be string or identifier literals",
                    ));
                }
            };
        let value = match &*key_value.value {
            Expr::Lit(Lit::Str(str_lit)) => str_lit
                .value
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| {
                    Diagnostic::new(
                        REPL_UNSUPPORTED,
                        "an import attribute value is not representable as UTF-8",
                    )
                })?,
            _ => {
                return Err(Diagnostic::new(
                    REPL_UNSUPPORTED,
                    "import attribute values must be string literals",
                ));
            }
        };
        if !seen.insert(key.clone()) {
            return Err(Diagnostic::new(
                REPL_UNSUPPORTED,
                format!("duplicate import attribute `{key}`"),
            ));
        }
        out.push((key, value));
    }
    Ok(out)
}

/// Renders the dynamic import expression's attribute argument, if any.
pub(crate) fn render_attrs(attrs: &[(String, String)]) -> String {
    if attrs.is_empty() {
        return String::new();
    }
    let mut out = String::from(", { with: { ");
    for (index, (key, value)) in attrs.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('[');
        out.push_str(&js_string_literal(key));
        out.push_str("]: ");
        out.push_str(&js_string_literal(value));
    }
    out.push_str(" } }");
    out
}

/// Returns the source expression for a named/default import read of a module
/// local. `module_local` is a generated fresh identifier.
pub(crate) fn import_property_expr(module_local: &str, export_name: &str) -> String {
    format!("{module_local}[{}]", js_string_literal(export_name))
}
