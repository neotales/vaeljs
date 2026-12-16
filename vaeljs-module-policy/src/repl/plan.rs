//! AST-aware turn planner and source rewriter.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use deno_ast::MediaType;
use deno_ast::ParseParams;
use deno_ast::SourceRangedForSpanned;
use deno_ast::StartSourcePos;
use deno_ast::parse_module;
use deno_ast::swc::ast::AssignExpr;
use deno_ast::swc::ast::AssignTarget;
use deno_ast::swc::ast::AssignTargetPat;
use deno_ast::swc::ast::Decl;
use deno_ast::swc::ast::Expr;
use deno_ast::swc::ast::ForHead;
use deno_ast::swc::ast::ForInStmt;
use deno_ast::swc::ast::ForOfStmt;
use deno_ast::swc::ast::ForStmt;
use deno_ast::swc::ast::Ident;
use deno_ast::swc::ast::MemberExpr;
use deno_ast::swc::ast::MemberProp;
use deno_ast::swc::ast::Module;
use deno_ast::swc::ast::ModuleDecl;
use deno_ast::swc::ast::ModuleItem;
use deno_ast::swc::ast::ObjectPatProp;
use deno_ast::swc::ast::Pass;
use deno_ast::swc::ast::Pat;
use deno_ast::swc::ast::Program;
use deno_ast::swc::ast::Prop;
use deno_ast::swc::ast::PropName;
use deno_ast::swc::ast::SimpleAssignTarget;
use deno_ast::swc::ast::Stmt;
use deno_ast::swc::ast::UpdateExpr;
use deno_ast::swc::ast::VarDeclOrExpr;
use deno_ast::swc::common::SyntaxContext;
use swc_ecma_visit::Visit;
use swc_ecma_visit::VisitWith;
use url::Url;

use super::BindingInfo;
use super::Diagnostic;
use super::Origin;
use super::PreparedTurn;
use super::REPL_DUPLICATE_BINDING;
use super::REPL_MAX_AST_VISITS;
use super::REPL_MAX_GENERATED_BYTES;
use super::REPL_SESSION_LIMIT;
use super::REPL_SYNTAX;
use super::REPL_UNSUPPORTED;
use super::bindings;
use super::imports::{
    ImportBindingSpec, ImportRecord, collect_imports, import_property_expr, render_attrs,
};
use super::probe::Complete;
use crate::cjs_exports::js_string_literal;

const MAX_REWRITE_DEPTH: usize = 256;

#[derive(Clone, Debug)]
struct Edit {
    start: usize,
    end: usize,
    replacement: String,
}

#[derive(Clone, Debug)]
struct ImportTarget {
    module_local: String,
    export_name: String,
}

struct FreshNames {
    used: HashSet<String>,
    next: u64,
}

impl FreshNames {
    fn new<'a>(
        user_identifiers: HashSet<String>,
        existing: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut used = user_identifiers;
        for name in existing {
            used.insert(name.to_owned());
        }
        used.insert("_".to_string());
        used.insert("_error".to_string());
        Self { used, next: 0 }
    }

    fn fresh(&mut self, prefix: &str) -> String {
        loop {
            let candidate = format!("__vael_{prefix}{}", self.next);
            self.next += 1;
            if self.used.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_turn(
    origin: &Origin,
    complete: Complete,
    module_path: PathBuf,
    module_url: Url,
    turn_number: u64,
    generation: u64,
    binding_revision: u64,
    existing: &BTreeMap<String, BindingInfo>,
) -> Result<PreparedTurn, Diagnostic> {
    let source = &complete.stripped_source;
    let parsed = parse_js_module(source, origin)?;
    let program = parsed.program();
    let Program::Module(raw_module) = program.as_ref() else {
        return Err(unsupported(origin, "source did not parse as a module"));
    };
    reject_unsupported(raw_module, origin)?;

    let (module, unresolved_ctxt) = parsed.globals().with(|marks| {
        let mut module = raw_module.clone();
        let mut program = Program::Module(module.clone());
        let mut resolver =
            swc_ecma_transforms_base::resolver(marks.unresolved, marks.top_level, false);
        resolver.process(&mut program);
        let Program::Module(resolved) = program else {
            unreachable!("resolver preserves module program");
        };
        module = resolved;
        let unresolved_ctxt = SyntaxContext::empty().apply_mark(marks.unresolved);
        (module, unresolved_ctxt)
    });

    let declarations =
        bindings::collect_declarations(&module).map_err(|diag| attach_origin(diag, origin))?;
    for declaration in &declarations {
        if existing.contains_key(&declaration.name) {
            return Err(Diagnostic::new(
                REPL_DUPLICATE_BINDING,
                format!(
                    "`{}` is already declared in this session; assign it instead or use .clear",
                    declaration.name
                ),
            )
            .with_origin(origin.display_path.display().to_string()));
        }
    }

    let import_records = collect_imports(&module).map_err(|diag| attach_origin(diag, origin))?;

    let mut user_identifiers = bindings::collect_identifiers(&module);
    for declaration in &declarations {
        user_identifiers.insert(declaration.name.clone());
    }
    let mut fresh = FreshNames::new(user_identifiers, existing.keys().map(String::as_str));
    let env_name = fresh.fresh("e");
    let helper_name = fresh.fresh("h");
    let result_name = fresh.fresh("r");

    let mut edits: Vec<Edit> = Vec::new();
    let mut prologue = String::new();
    let mut import_targets: HashMap<deno_ast::swc::ast::Id, ImportTarget> = HashMap::new();
    let mut published_imports: HashMap<String, String> = HashMap::new();

    for record in &import_records {
        lower_import_record(
            record,
            &mut fresh,
            &env_name,
            &helper_name,
            &mut prologue,
            &mut edits,
            &mut import_targets,
            &mut published_imports,
        )?;
    }

    let mut existing_names: HashSet<String> = existing.keys().cloned().collect();
    existing_names.insert("_".to_string());
    existing_names.insert("_error".to_string());

    let mut rewriter = Rewriter {
        env_name: &env_name,
        existing_names: &existing_names,
        import_targets: &import_targets,
        unresolved_ctxt,
        edits: Vec::new(),
        depth: 0,
        visits: 0,
        aborted: None,
    };
    for item in &module.body {
        match item {
            ModuleItem::ModuleDecl(ModuleDecl::Import(_)) => {}
            ModuleItem::ModuleDecl(_) => {}
            ModuleItem::Stmt(_) => {
                rewriter.visit_module_item(item);
            }
        }
    }
    if let Some(reason) = rewriter.aborted {
        return Err(Diagnostic::new(REPL_SESSION_LIMIT, reason)
            .with_origin(origin.display_path.display().to_string()));
    }
    edits.extend(rewriter.edits);

    // Capture only the last nonempty top-level expression statement.
    let mut captured = false;
    let last_item = module.body.iter().rev().find(|item| !is_empty_item(item));
    if let Some(ModuleItem::Stmt(Stmt::Expr(expr_stmt))) = last_item {
        let (stmt_start, stmt_end) = span_bytes(expr_stmt);
        let (expr_start, expr_end) = span_bytes(&expr_stmt.expr);
        let expr_source = apply_edits_to_range(source, &edits, expr_start, expr_end);
        edits.retain(|edit| !(edit.start >= stmt_start && edit.end <= stmt_end));
        edits.push(Edit {
            start: stmt_start,
            end: stmt_end,
            replacement: format!("const {result_name} = ({expr_source});"),
        });
        captured = true;
    }

    let edited_body = apply_edits(source, &edits)?;
    let descriptors = render_bindings(&declarations, &published_imports);
    let mut generated = String::new();
    generated.push_str("export default async (");
    generated.push_str(&env_name);
    generated.push_str(", ");
    generated.push_str(&helper_name);
    generated.push_str(") => {\n");
    if !prologue.is_empty() {
        generated.push_str(&prologue);
        if !prologue.ends_with('\n') {
            generated.push('\n');
        }
    }
    generated.push_str(&edited_body);
    generated.push_str("\n;\n");
    if !captured {
        generated.push_str("const ");
        generated.push_str(&result_name);
        generated.push_str(" = void 0;\n");
    }
    generated.push_str("return ");
    generated.push_str(&helper_name);
    generated.push_str(".success(");
    generated.push_str(&result_name);
    generated.push_str(", [");
    generated.push_str(&descriptors);
    generated.push_str("]);\n};\n");

    if generated.len() > REPL_MAX_GENERATED_BYTES {
        return Err(
            Diagnostic::new(REPL_SESSION_LIMIT, "generated source exceeds 1 MiB")
                .with_origin(origin.display_path.display().to_string()),
        );
    }
    // Reparse the generated source; invalid generated code is an internal
    // diagnostic, never a fallback to raw evaluation.
    let generated_url = module_url.clone();
    let generated_params = ParseParams {
        specifier: generated_url,
        text: generated.clone().into(),
        media_type: MediaType::JavaScript,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    };
    match parse_module(generated_params) {
        Ok(parsed) if parsed.diagnostics().is_empty() => {}
        Ok(parsed) => {
            let message = parsed
                .diagnostics()
                .first()
                .map(|diag| diag.kind().msg().into_owned())
                .unwrap_or_else(|| "generated source had recovered diagnostics".to_string());
            return Err(
                Diagnostic::new(REPL_SYNTAX, "invalid generated turn source")
                    .with_origin(origin.display_path.display().to_string())
                    .with_cause(message),
            );
        }
        Err(diag) => {
            return Err(
                Diagnostic::new(REPL_SYNTAX, "invalid generated turn source")
                    .with_origin(origin.display_path.display().to_string())
                    .with_cause(diag.kind().msg().into_owned()),
            );
        }
    }

    Ok(PreparedTurn {
        turn: turn_number,
        generation,
        binding_revision,
        origin: origin.clone(),
        original_source: complete.normalized_source,
        stripped_source: complete.stripped_source,
        generated_source: generated,
        module_path,
        module_url,
        new_bindings: declarations,
    })
}

fn attach_origin(mut diag: Diagnostic, origin: &Origin) -> Diagnostic {
    if diag.origin.is_none() {
        diag.origin = Some(origin.display_path.display().to_string());
    }
    diag
}

fn unsupported(origin: &Origin, message: &str) -> Diagnostic {
    Diagnostic::new(REPL_UNSUPPORTED, message)
        .with_origin(origin.display_path.display().to_string())
}

fn parse_js_module(source: &str, origin: &Origin) -> Result<deno_ast::ParsedSource, Diagnostic> {
    let url = origin.file_url();
    let params = ParseParams {
        specifier: url,
        text: source.to_owned().into(),
        media_type: MediaType::JavaScript,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    };
    let parsed = parse_module(params).map_err(|diag| {
        Diagnostic::new(REPL_SYNTAX, diag.kind().msg().into_owned())
            .with_origin(origin.display_path.display().to_string())
            .with_cause(diag.kind().msg().into_owned())
    })?;
    if !parsed.diagnostics().is_empty() {
        let first = &parsed.diagnostics()[0];
        return Err(
            Diagnostic::new(REPL_SYNTAX, first.kind().msg().into_owned())
                .with_origin(origin.display_path.display().to_string())
                .with_cause(first.kind().msg().into_owned()),
        );
    }
    Ok(parsed)
}

fn reject_unsupported(module: &Module, origin: &Origin) -> Result<(), Diagnostic> {
    for item in &module.body {
        match item {
            ModuleItem::ModuleDecl(decl) => match decl {
                ModuleDecl::Import(_) => {}
                ModuleDecl::ExportDecl(_)
                | ModuleDecl::ExportNamed(_)
                | ModuleDecl::ExportDefaultDecl(_)
                | ModuleDecl::ExportDefaultExpr(_)
                | ModuleDecl::ExportAll(_)
                | ModuleDecl::TsImportEquals(_)
                | ModuleDecl::TsExportAssignment(_)
                | ModuleDecl::TsNamespaceExport(_) => {
                    return Err(unsupported(
                        origin,
                        "exports are not supported in the interactive shell",
                    ));
                }
            },
            ModuleItem::Stmt(stmt) => {
                if let Stmt::Decl(Decl::Using(_)) = stmt {
                    return Err(unsupported(
                        origin,
                        "using declarations are not supported in the interactive shell",
                    ));
                }
            }
        }
    }
    let mut scanner = UnsupportedScanner { found: None };
    module.visit_with(&mut scanner);
    if let Some(message) = scanner.found {
        return Err(unsupported(origin, message));
    }
    Ok(())
}

struct UnsupportedScanner {
    found: Option<&'static str>,
}

impl Visit for UnsupportedScanner {
    fn visit_decl(&mut self, node: &Decl) {
        if matches!(node, Decl::Using(_)) {
            self.found = Some("using declarations are not supported in the interactive shell");
            return;
        }
        node.visit_children_with(self);
    }

    fn visit_return_stmt(&mut self, _node: &deno_ast::swc::ast::ReturnStmt) {
        // A top-level return is rejected by the parser as a module early
        // error; nested returns are ordinary function returns.
    }
}

fn is_empty_item(item: &ModuleItem) -> bool {
    matches!(item, ModuleItem::Stmt(Stmt::Empty(_)))
}

fn span_bytes<T: SourceRangedForSpanned>(node: &T) -> (usize, usize) {
    (
        node.start().as_byte_index(StartSourcePos::START_SOURCE_POS),
        node.end().as_byte_index(StartSourcePos::START_SOURCE_POS),
    )
}

fn ident_span(ident: &Ident) -> (usize, usize) {
    span_bytes(ident)
}

#[allow(clippy::too_many_arguments)]
fn lower_import_record(
    record: &ImportRecord,
    fresh: &mut FreshNames,
    env_name: &str,
    helper_name: &str,
    prologue: &mut String,
    edits: &mut Vec<Edit>,
    targets: &mut HashMap<deno_ast::swc::ast::Id, ImportTarget>,
    published: &mut HashMap<String, String>,
) -> Result<(), Diagnostic> {
    let _ = env_name;
    let spec = js_string_literal(&record.specifier);
    let attrs = render_attrs(&record.attrs);
    if record.bindings.is_empty() {
        prologue.push_str(&format!("await import({spec}{attrs});\n"));
    } else {
        let module_local = fresh.fresh("m");
        prologue.push_str(&format!(
            "const {module_local} = await import({spec}{attrs});\n"
        ));
        for binding in &record.bindings {
            match binding {
                ImportBindingSpec::Namespace { local_name, .. } => {
                    let local_literal = js_string_literal(local_name);
                    prologue.push_str(&format!("const {local_name} = {module_local};\n"));
                    let _ = local_literal;
                    published.insert(local_name.clone(), local_name.clone());
                }
                ImportBindingSpec::Default { local_name, .. } => {
                    prologue.push_str(&format!(
                        "{helper_name}.requireExport({module_local}, {});\n",
                        js_string_literal("default")
                    ));
                    let expr = import_property_expr(&module_local, "default");
                    targets.insert(
                        binding.local_id(),
                        ImportTarget {
                            module_local: module_local.clone(),
                            export_name: "default".to_string(),
                        },
                    );
                    published.insert(local_name.clone(), expr);
                }
                ImportBindingSpec::Named {
                    local_name,
                    export_name,
                    ..
                } => {
                    prologue.push_str(&format!(
                        "{helper_name}.requireExport({module_local}, {});\n",
                        js_string_literal(export_name)
                    ));
                    let expr = import_property_expr(&module_local, export_name);
                    targets.insert(
                        binding.local_id(),
                        ImportTarget {
                            module_local: module_local.clone(),
                            export_name: export_name.clone(),
                        },
                    );
                    published.insert(local_name.clone(), expr);
                }
            }
        }
    }
    edits.push(Edit {
        start: record.start,
        end: record.end,
        replacement: ";".to_string(),
    });
    Ok(())
}

fn render_bindings(
    declarations: &[BindingInfo],
    published_imports: &HashMap<String, String>,
) -> String {
    let mut entries = Vec::with_capacity(declarations.len());
    for declaration in declarations {
        let name_literal = js_string_literal(&declaration.name);
        if let Some(expression) = published_imports.get(&declaration.name) {
            entries.push(format!("[{name_literal}, () => {expression}]"));
        } else if declaration.mutable {
            entries.push(format!(
                "[{name_literal}, () => {}, (fresh) => {{ {} = fresh; }}]",
                declaration.name, declaration.name
            ));
        } else {
            entries.push(format!("[{name_literal}, () => {}]", declaration.name));
        }
    }
    entries.join(", ")
}

fn apply_edits(source: &str, edits: &[Edit]) -> Result<String, Diagnostic> {
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort_by_key(|edit| (edit.start, edit.end));
    let mut out = String::with_capacity(source.len() + 256);
    let mut cursor = 0usize;
    for edit in sorted {
        if edit.start < cursor || edit.start > edit.end || edit.end > source.len() {
            return Err(Diagnostic::new(
                REPL_SYNTAX,
                "internal source edit overlap or out-of-range span",
            ));
        }
        out.push_str(&source[cursor..edit.start]);
        out.push_str(&edit.replacement);
        cursor = edit.end;
    }
    out.push_str(&source[cursor..]);
    Ok(out)
}

fn apply_edits_to_range(source: &str, edits: &[Edit], start: usize, end: usize) -> String {
    let mut inside: Vec<Edit> = edits
        .iter()
        .filter(|edit| edit.start >= start && edit.end <= end)
        .map(|edit| Edit {
            start: edit.start - start,
            end: edit.end - start,
            replacement: edit.replacement.clone(),
        })
        .collect();
    inside.sort_by_key(|edit| (edit.start, edit.end));
    let slice = &source[start.min(source.len())..end.min(source.len())];
    let mut out = String::with_capacity(slice.len() + 32);
    let mut cursor = 0usize;
    for edit in inside {
        if edit.start < cursor || edit.start > edit.end || edit.end > slice.len() {
            continue;
        }
        out.push_str(&slice[cursor..edit.start]);
        out.push_str(&edit.replacement);
        cursor = edit.end;
    }
    out.push_str(&slice[cursor..]);
    out
}

struct Rewriter<'a> {
    env_name: &'a str,
    existing_names: &'a HashSet<String>,
    import_targets: &'a HashMap<deno_ast::swc::ast::Id, ImportTarget>,
    unresolved_ctxt: SyntaxContext,
    edits: Vec<Edit>,
    depth: usize,
    visits: usize,
    aborted: Option<&'static str>,
}

impl<'a> Rewriter<'a> {
    fn enter(&mut self) -> bool {
        if self.aborted.is_some() {
            return false;
        }
        if self.depth >= MAX_REWRITE_DEPTH {
            self.aborted = Some("AST exceeds the visitor nesting limit");
            return false;
        }
        if self.visits >= REPL_MAX_AST_VISITS {
            self.aborted = Some("AST exceeds the visit budget");
            return false;
        }
        self.depth += 1;
        self.visits += 1;
        true
    }

    fn exit(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn env_cell(&self, name: &str) -> String {
        format!("{}[{}]", self.env_name, js_string_literal(name))
    }

    fn read_replacement(&self, ident: &Ident) -> Option<String> {
        let key = (ident.sym.clone(), ident.ctxt);
        if let Some(target) = self.import_targets.get(&key) {
            return Some(format!(
                "(0, {})",
                import_property_expr(&target.module_local, &target.export_name)
            ));
        }
        if ident.ctxt == self.unresolved_ctxt && self.existing_names.contains(ident.sym.as_ref()) {
            return Some(format!("(0, {})", self.env_cell(ident.sym.as_ref())));
        }
        None
    }

    fn write_replacement(&self, ident: &Ident) -> Option<String> {
        let key = (ident.sym.clone(), ident.ctxt);
        if let Some(target) = self.import_targets.get(&key) {
            return Some(import_property_expr(
                &target.module_local,
                &target.export_name,
            ));
        }
        if ident.ctxt == self.unresolved_ctxt && self.existing_names.contains(ident.sym.as_ref()) {
            return Some(self.env_cell(ident.sym.as_ref()));
        }
        None
    }

    fn edit_ident(&mut self, ident: &Ident, replacement: String) {
        let (start, end) = ident_span(ident);
        if self
            .edits
            .iter()
            .any(|edit| edit.start == start && edit.end == end)
        {
            return;
        }
        self.edits.push(Edit {
            start,
            end,
            replacement,
        });
    }

    fn rewrite_ident_read(&mut self, ident: &Ident) {
        if let Some(replacement) = self.read_replacement(ident) {
            self.edit_ident(ident, replacement);
        }
    }

    fn rewrite_ident_write(&mut self, ident: &Ident) {
        if let Some(replacement) = self.write_replacement(ident) {
            self.edit_ident(ident, replacement);
        }
    }

    fn rewrite_assign_target(&mut self, target: &AssignTarget) {
        match target {
            AssignTarget::Simple(simple) => self.rewrite_simple_target(simple),
            AssignTarget::Pat(pat) => match pat {
                AssignTargetPat::Array(array) => self.rewrite_array_pat(array),
                AssignTargetPat::Object(object) => self.rewrite_object_pat(object),
                AssignTargetPat::Invalid(_) => {}
            },
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    fn rewrite_simple_target(&mut self, target: &SimpleAssignTarget) {
        match target {
            SimpleAssignTarget::Ident(ident) => self.rewrite_ident_write(&ident.id),
            SimpleAssignTarget::Member(member) => self.visit_member_read(member),
            SimpleAssignTarget::SuperProp(super_prop) => {
                if let deno_ast::swc::ast::SuperProp::Computed(computed) = &super_prop.prop {
                    computed.expr.visit_with(self);
                }
            }
            SimpleAssignTarget::Paren(paren) => self.rewrite_update_arg(&paren.expr),
            SimpleAssignTarget::OptChain(opt) => {
                // Optional chaining is not a valid assignment target, but walk
                // it defensively as a read expression.
                opt.visit_with(self);
            }
            SimpleAssignTarget::TsAs(ts) => self.rewrite_update_arg(&ts.expr),
            SimpleAssignTarget::TsSatisfies(ts) => self.rewrite_update_arg(&ts.expr),
            SimpleAssignTarget::TsNonNull(ts) => self.rewrite_update_arg(&ts.expr),
            SimpleAssignTarget::TsTypeAssertion(ts) => self.rewrite_update_arg(&ts.expr),
            SimpleAssignTarget::TsInstantiation(ts) => self.rewrite_update_arg(&ts.expr),
            SimpleAssignTarget::Invalid(_) => {}
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    fn rewrite_update_arg(&mut self, expr: &Expr) {
        match expr {
            Expr::Ident(ident) => self.rewrite_ident_write(ident),
            Expr::Member(member) => self.visit_member_read(member),
            Expr::Paren(paren) => self.rewrite_update_arg(&paren.expr),
            Expr::TsAs(ts) => self.rewrite_update_arg(&ts.expr),
            Expr::TsSatisfies(ts) => self.rewrite_update_arg(&ts.expr),
            Expr::TsNonNull(ts) => self.rewrite_update_arg(&ts.expr),
            Expr::TsConstAssertion(ts) => self.rewrite_update_arg(&ts.expr),
            other => other.visit_with(self),
        }
    }

    fn visit_member_read(&mut self, member: &MemberExpr) {
        member.obj.visit_with(self);
        if let MemberProp::Computed(computed) = &member.prop {
            computed.expr.visit_with(self);
        }
    }

    fn rewrite_assign_pat(&mut self, pat: &Pat) {
        match pat {
            Pat::Ident(ident) => self.rewrite_ident_write(&ident.id),
            Pat::Array(array) => self.rewrite_array_pat(array),
            Pat::Rest(rest) => self.rewrite_assign_pat(&rest.arg),
            Pat::Object(object) => self.rewrite_object_pat(object),
            Pat::Assign(assign) => {
                self.rewrite_assign_pat(&assign.left);
                assign.right.visit_with(self);
            }
            Pat::Expr(expr) => self.rewrite_update_arg(expr),
            Pat::Invalid(_) => {}
        }
    }

    fn rewrite_array_pat(&mut self, array: &deno_ast::swc::ast::ArrayPat) {
        for element in array.elems.iter().flatten() {
            self.rewrite_assign_pat(element);
        }
    }

    fn rewrite_object_pat(&mut self, object: &deno_ast::swc::ast::ObjectPat) {
        for prop in &object.props {
            match prop {
                ObjectPatProp::KeyValue(key_value) => {
                    if let PropName::Computed(computed) = &key_value.key {
                        computed.expr.visit_with(self);
                    }
                    self.rewrite_assign_pat(&key_value.value);
                }
                ObjectPatProp::Assign(assign) => {
                    if let Some(replacement) = self.write_replacement(&assign.key.id) {
                        let (start, end) = ident_span(&assign.key.id);
                        self.edits.push(Edit {
                            start,
                            end,
                            replacement: format!("{}: {replacement}", assign.key.id.sym),
                        });
                    }
                    if let Some(value) = &assign.value {
                        value.visit_with(self);
                    }
                }
                ObjectPatProp::Rest(rest) => self.rewrite_assign_pat(&rest.arg),
            }
        }
    }
}

impl<'a> Visit for Rewriter<'a> {
    fn visit_module_item(&mut self, node: &ModuleItem) {
        if !self.enter() {
            return;
        }
        match node {
            ModuleItem::ModuleDecl(ModuleDecl::Import(_)) => {}
            other => other.visit_children_with(self),
        }
        self.exit();
    }

    fn visit_stmt(&mut self, node: &Stmt) {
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

    fn visit_prop(&mut self, node: &Prop) {
        if !self.enter() {
            return;
        }
        match node {
            Prop::Shorthand(ident) => {
                if let Some(replacement) = self.read_replacement(ident) {
                    let (start, end) = ident_span(ident);
                    self.edits.push(Edit {
                        start,
                        end,
                        replacement: format!("{}: {replacement}", ident.sym),
                    });
                }
            }
            other => other.visit_children_with(self),
        }
        self.exit();
    }

    fn visit_ident(&mut self, node: &Ident) {
        if !self.enter() {
            return;
        }
        self.rewrite_ident_read(node);
        self.exit();
    }

    fn visit_assign_expr(&mut self, node: &AssignExpr) {
        if !self.enter() {
            return;
        }
        self.rewrite_assign_target(&node.left);
        node.right.visit_with(self);
        self.exit();
    }

    fn visit_update_expr(&mut self, node: &UpdateExpr) {
        if !self.enter() {
            return;
        }
        self.rewrite_update_arg(&node.arg);
        self.exit();
    }

    fn visit_for_stmt(&mut self, node: &ForStmt) {
        if !self.enter() {
            return;
        }
        match &node.init {
            Some(VarDeclOrExpr::VarDecl(var)) => var.visit_with(self),
            Some(VarDeclOrExpr::Expr(expr)) => expr.visit_with(self),
            None => {}
        }
        if let Some(test) = &node.test {
            test.visit_with(self);
        }
        if let Some(update) = &node.update {
            update.visit_with(self);
        }
        node.body.visit_with(self);
        self.exit();
    }

    fn visit_for_in_stmt(&mut self, node: &ForInStmt) {
        if !self.enter() {
            return;
        }
        self.rewrite_for_head(&node.left);
        node.right.visit_with(self);
        node.body.visit_with(self);
        self.exit();
    }

    fn visit_for_of_stmt(&mut self, node: &ForOfStmt) {
        if !self.enter() {
            return;
        }
        self.rewrite_for_head(&node.left);
        node.right.visit_with(self);
        node.body.visit_with(self);
        self.exit();
    }

    fn visit_labeled_stmt(&mut self, node: &deno_ast::swc::ast::LabeledStmt) {
        if !self.enter() {
            return;
        }
        node.body.visit_with(self);
        self.exit();
    }

    fn visit_break_stmt(&mut self, _node: &deno_ast::swc::ast::BreakStmt) {}
    fn visit_continue_stmt(&mut self, _node: &deno_ast::swc::ast::ContinueStmt) {}

    fn visit_module_decl(&mut self, node: &ModuleDecl) {
        match node {
            ModuleDecl::Import(_) => {}
            _ => node.visit_children_with(self),
        }
    }

    fn visit_prop_name(&mut self, node: &PropName) {
        if let PropName::Computed(computed) = node {
            computed.expr.visit_with(self);
        }
    }
}

impl<'a> Rewriter<'a> {
    fn rewrite_for_head(&mut self, head: &ForHead) {
        match head {
            ForHead::VarDecl(var) => var.visit_with(self),
            ForHead::UsingDecl(using) => using.visit_with(self),
            ForHead::Pat(pat) => self.rewrite_assign_pat(pat),
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }
}
