//! Scope-aware collection of the bindings a turn publishes.

use std::collections::HashMap;

use deno_ast::swc::ast::Decl;
use deno_ast::swc::ast::Module;
use deno_ast::swc::ast::ModuleDecl;
use deno_ast::swc::ast::ModuleItem;
use deno_ast::swc::ast::ObjectPatProp;
use deno_ast::swc::ast::Pat;
use deno_ast::swc::ast::Stmt;
use deno_ast::swc::ast::VarDeclKind;
use swc_ecma_visit::Visit;
use swc_ecma_visit::VisitWith;

use super::BindingInfo;
use super::Diagnostic;
use super::REPL_DUPLICATE_BINDING;
use super::REPL_MAX_AST_VISITS;
use super::REPL_MAX_DECLARATIONS;
use super::REPL_SESSION_LIMIT;

const MAX_VISITOR_DEPTH: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclKind {
    Var,
    Mutable,
    Const,
    Import,
}

impl DeclKind {
    fn mutable(self) -> bool {
        matches!(self, DeclKind::Var | DeclKind::Mutable)
    }
}

/// A collection of declarations in source order plus duplicate validation.
pub(crate) fn collect_declarations(module: &Module) -> Result<Vec<BindingInfo>, Diagnostic> {
    let mut collector = Collector {
        order: Vec::new(),
        kinds: HashMap::new(),
        depth: 0,
        visits: 0,
    };
    for item in &module.body {
        collector.visit_module_item_top(item)?;
    }
    let mut out = Vec::with_capacity(collector.order.len());
    for name in collector.order {
        let kind = collector.kinds[&name];
        out.push(BindingInfo {
            name,
            mutable: kind.mutable(),
        });
    }
    Ok(out)
}

struct Collector {
    order: Vec<String>,
    kinds: HashMap<String, DeclKind>,
    depth: usize,
    visits: usize,
}

impl Collector {
    fn enter(&mut self) -> Result<(), Diagnostic> {
        if self.depth >= MAX_VISITOR_DEPTH {
            return Err(Diagnostic::new(
                REPL_SESSION_LIMIT,
                "AST exceeds the visitor nesting limit",
            ));
        }
        if self.visits >= REPL_MAX_AST_VISITS {
            return Err(Diagnostic::new(
                REPL_SESSION_LIMIT,
                "AST exceeds the visit budget",
            ));
        }
        self.depth += 1;
        self.visits += 1;
        Ok(())
    }

    fn exit(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn record(&mut self, name: String, kind: DeclKind) -> Result<(), Diagnostic> {
        if self.order.len() >= REPL_MAX_DECLARATIONS && !self.kinds.contains_key(&name) {
            return Err(Diagnostic::new(
                REPL_SESSION_LIMIT,
                "too many declarations in one turn",
            ));
        }
        match self.kinds.get(&name) {
            Some(previous) if *previous == kind && kind == DeclKind::Var => Ok(()),
            Some(_) => Err(Diagnostic::new(
                REPL_DUPLICATE_BINDING,
                format!(
                    "`{name}` is declared more than once in this turn; use .clear or a unique name"
                ),
            )),
            None => {
                self.kinds.insert(name.clone(), kind);
                self.order.push(name);
                Ok(())
            }
        }
    }

    fn visit_module_item_top(&mut self, item: &ModuleItem) -> Result<(), Diagnostic> {
        self.enter()?;
        let result = match item {
            ModuleItem::ModuleDecl(decl) => match decl {
                ModuleDecl::Import(import) => {
                    for specifier in &import.specifiers {
                        let local = match specifier {
                            deno_ast::swc::ast::ImportSpecifier::Named(named) => &named.local,
                            deno_ast::swc::ast::ImportSpecifier::Default(default) => &default.local,
                            deno_ast::swc::ast::ImportSpecifier::Namespace(namespace) => {
                                &namespace.local
                            }
                        };
                        self.record(local.sym.to_string(), DeclKind::Import)?;
                    }
                    Ok(())
                }
                ModuleDecl::ExportDecl(export) => self.collect_decl(&export.decl, true),
                ModuleDecl::ExportDefaultDecl(decl) => {
                    if let deno_ast::swc::ast::DefaultDecl::Fn(func) = &decl.decl
                        && let Some(ident) = &func.ident
                    {
                        self.record(ident.sym.to_string(), DeclKind::Mutable)?;
                    }
                    Ok(())
                }
                _ => Ok(()),
            },
            ModuleItem::Stmt(stmt) => match stmt {
                Stmt::Decl(decl) => self.collect_decl(decl, true),
                Stmt::Block(_)
                | Stmt::With(_)
                | Stmt::Labeled(_)
                | Stmt::If(_)
                | Stmt::Switch(_)
                | Stmt::Try(_)
                | Stmt::While(_)
                | Stmt::DoWhile(_)
                | Stmt::For(_)
                | Stmt::ForIn(_)
                | Stmt::ForOf(_) => self.collect_block_vars(stmt),
                _ => Ok(()),
            },
        };
        self.exit();
        result
    }

    fn collect_decl(&mut self, decl: &Decl, top_level: bool) -> Result<(), Diagnostic> {
        match decl {
            Decl::Var(var) => {
                let kind = match var.kind {
                    VarDeclKind::Var => DeclKind::Var,
                    VarDeclKind::Let => DeclKind::Mutable,
                    VarDeclKind::Const => DeclKind::Const,
                };
                if top_level || var.kind == VarDeclKind::Var {
                    for declarator in &var.decls {
                        self.collect_pat(&declarator.name, kind)?;
                    }
                }
                Ok(())
            }
            Decl::Fn(func) if top_level => {
                self.record(func.ident.sym.to_string(), DeclKind::Mutable)
            }
            Decl::Class(class) if top_level => {
                self.record(class.ident.sym.to_string(), DeclKind::Mutable)
            }
            _ => Ok(()),
        }
    }

    fn collect_pat(&mut self, pat: &Pat, kind: DeclKind) -> Result<(), Diagnostic> {
        self.enter()?;
        let result = match pat {
            Pat::Ident(ident) => self.record(ident.id.sym.to_string(), kind),
            Pat::Array(array) => {
                let mut result = Ok(());
                for element in array.elems.iter().flatten() {
                    result = self.collect_pat(element, kind);
                    if result.is_err() {
                        break;
                    }
                }
                result
            }
            Pat::Rest(rest) => self.collect_pat(&rest.arg, kind),
            Pat::Object(object) => {
                let mut result = Ok(());
                for prop in &object.props {
                    result = match prop {
                        ObjectPatProp::KeyValue(key_value) => {
                            self.collect_pat(&key_value.value, kind)
                        }
                        ObjectPatProp::Assign(assign) => {
                            self.record(assign.key.id.sym.to_string(), kind)
                        }
                        ObjectPatProp::Rest(rest) => self.collect_pat(&rest.arg, kind),
                    };
                    if result.is_err() {
                        break;
                    }
                }
                result
            }
            Pat::Assign(assign) => self.collect_pat(&assign.left, kind),
            Pat::Invalid(_) | Pat::Expr(_) => Ok(()),
        };
        self.exit();
        result
    }

    /// Collects function-scoped `var` declarations inside module-level blocks,
    /// loops, and try statements without entering functions, methods, or class
    /// static blocks.
    fn collect_block_vars(&mut self, stmt: &Stmt) -> Result<(), Diagnostic> {
        self.enter()?;
        let result = match stmt {
            Stmt::Block(block) => {
                let mut result = Ok(());
                for item in &block.stmts {
                    result = self.collect_block_stmt(item);
                    if result.is_err() {
                        break;
                    }
                }
                result
            }
            Stmt::With(with_stmt) => self.collect_block_vars(&with_stmt.body),
            Stmt::Labeled(labeled) => self.collect_block_vars(&labeled.body),
            Stmt::If(if_stmt) => {
                let result = self.collect_block_vars(&if_stmt.cons);
                if result.is_ok()
                    && let Some(alt) = &if_stmt.alt
                {
                    self.collect_block_vars(alt)
                } else {
                    result
                }
            }
            Stmt::Switch(switch) => {
                let mut result = Ok(());
                for case in &switch.cases {
                    for item in &case.cons {
                        result = self.collect_block_stmt(item);
                        if result.is_err() {
                            break;
                        }
                    }
                    if result.is_err() {
                        break;
                    }
                }
                result
            }
            Stmt::Try(try_stmt) => {
                let mut result = self.collect_block_vars(&Stmt::Block(try_stmt.block.clone()));
                if result.is_ok()
                    && let Some(handler) = &try_stmt.handler
                {
                    result = self.collect_block_vars(&Stmt::Block(handler.body.clone()));
                }
                if result.is_ok()
                    && let Some(finalizer) = &try_stmt.finalizer
                {
                    result = self.collect_block_vars(&Stmt::Block(finalizer.clone()));
                }
                result
            }
            Stmt::While(while_stmt) => self.collect_block_vars(&while_stmt.body),
            Stmt::DoWhile(do_stmt) => self.collect_block_vars(&do_stmt.body),
            Stmt::For(for_stmt) => {
                if let Some(deno_ast::swc::ast::VarDeclOrExpr::VarDecl(var)) = &for_stmt.init
                    && var.kind == VarDeclKind::Var
                {
                    for declarator in &var.decls {
                        self.collect_pat(&declarator.name, DeclKind::Var)?;
                    }
                }
                self.collect_block_vars(&for_stmt.body)
            }
            Stmt::ForIn(for_in) => {
                if let deno_ast::swc::ast::ForHead::VarDecl(var) = &for_in.left
                    && var.kind == VarDeclKind::Var
                {
                    for declarator in &var.decls {
                        self.collect_pat(&declarator.name, DeclKind::Var)?;
                    }
                }
                self.collect_block_vars(&for_in.body)
            }
            Stmt::ForOf(for_of) => {
                if let deno_ast::swc::ast::ForHead::VarDecl(var) = &for_of.left
                    && var.kind == VarDeclKind::Var
                {
                    for declarator in &var.decls {
                        self.collect_pat(&declarator.name, DeclKind::Var)?;
                    }
                }
                self.collect_block_vars(&for_of.body)
            }
            _ => Ok(()),
        };
        self.exit();
        result
    }

    fn collect_block_stmt(&mut self, stmt: &Stmt) -> Result<(), Diagnostic> {
        match stmt {
            Stmt::Decl(Decl::Var(var)) if var.kind == VarDeclKind::Var => {
                self.collect_decl(&Decl::Var(var.clone()), false)
            }
            // Block-scoped declarations (let/const/class/function) are not
            // published from nested blocks.
            Stmt::Decl(_) => Ok(()),
            other => self.collect_block_vars(other),
        }
    }
}

/// Collects every decoded identifier spelling in the module (including
/// escaped spellings, whose AST symbol is decoded) so generated locals never
/// collide with user identifiers.
pub(crate) fn collect_identifiers(module: &Module) -> std::collections::HashSet<String> {
    let mut collector = IdentifierCollector {
        names: std::collections::HashSet::new(),
    };
    module.visit_with(&mut collector);
    collector.names
}

struct IdentifierCollector {
    names: std::collections::HashSet<String>,
}

impl Visit for IdentifierCollector {
    fn visit_ident(&mut self, node: &deno_ast::swc::ast::Ident) {
        self.names.insert(node.sym.to_string());
    }

    fn visit_ident_name(&mut self, node: &deno_ast::swc::ast::IdentName) {
        self.names.insert(node.sym.to_string());
    }

    fn visit_binding_ident(&mut self, node: &deno_ast::swc::ast::BindingIdent) {
        self.names.insert(node.id.sym.to_string());
    }

    fn visit_private_name(&mut self, node: &deno_ast::swc::ast::PrivateName) {
        self.names.insert(node.name.to_string());
    }
}
