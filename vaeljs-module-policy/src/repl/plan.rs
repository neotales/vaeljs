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
use super::imports::{ImportBindingSpec, ImportRecord, collect_imports};
use super::probe::Complete;
use crate::cjs_exports::js_string_literal;

const MAX_REWRITE_DEPTH: usize = 256;
const REPL_MAX_SCRATCH_BYTES: usize = REPL_MAX_GENERATED_BYTES * 4;

#[derive(Clone, Debug)]
struct Edit {
    start: usize,
    end: usize,
    replacement: String,
}

#[derive(Clone, Debug)]
struct ImportTarget {
    member_expr: String,
}

/// Incremental byte budget for intermediate rewrites, separate from the final
/// generated-output byte limit enforced on the assembled turn source.
struct GeneratedBudget {
    used: usize,
    limit: usize,
}

impl GeneratedBudget {
    fn new() -> Self {
        Self {
            used: 0,
            limit: REPL_MAX_SCRATCH_BYTES,
        }
    }

    fn charge(&mut self, bytes: usize) -> Result<(), Diagnostic> {
        let next = self
            .used
            .checked_add(bytes)
            .filter(|total| *total <= self.limit)
            .ok_or_else(limit_diagnostic)?;
        self.used = next;
        Ok(())
    }
}

fn limit_diagnostic() -> Diagnostic {
    Diagnostic::new(REPL_SESSION_LIMIT, "generated source exceeds 1 MiB")
}

fn escaped_js_literal_len(value: &str) -> usize {
    let mut len = 2usize;
    for ch in value.chars() {
        len = len.saturating_add(match ch {
            '\\' | '"' | '\n' | '\r' | '\t' => 2,
            '\u{2028}' | '\u{2029}' => 6,
            c if c.is_control() => 6,
            c => c.len_utf8(),
        });
    }
    len
}

fn encode_literal_budgeted(
    value: &str,
    budget: &mut GeneratedBudget,
) -> Result<String, Diagnostic> {
    budget.charge(escaped_js_literal_len(value))?;
    Ok(js_string_literal(value))
}

fn push_budgeted(
    out: &mut String,
    piece: &str,
    budget: &mut GeneratedBudget,
) -> Result<(), Diagnostic> {
    budget.charge(piece.len())?;
    out.push_str(piece);
    Ok(())
}

fn format_budgeted(pieces: &[&str], budget: &mut GeneratedBudget) -> Result<String, Diagnostic> {
    let total = pieces
        .iter()
        .try_fold(0usize, |sum, piece| sum.checked_add(piece.len()))
        .ok_or_else(limit_diagnostic)?;
    budget.charge(total)?;
    let mut out = String::with_capacity(total);
    for piece in pieces {
        out.push_str(piece);
    }
    Ok(out)
}

fn render_attrs_budgeted(
    attrs: &[(String, String)],
    budget: &mut GeneratedBudget,
) -> Result<String, Diagnostic> {
    if attrs.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    push_budgeted(&mut out, ", { with: { ", budget)?;
    for (index, (key, value)) in attrs.iter().enumerate() {
        if index > 0 {
            push_budgeted(&mut out, ", ", budget)?;
        }
        push_budgeted(&mut out, "[", budget)?;
        let key_literal = encode_literal_budgeted(key, budget)?;
        push_budgeted(&mut out, &key_literal, budget)?;
        push_budgeted(&mut out, "]: ", budget)?;
        let value_literal = encode_literal_budgeted(value, budget)?;
        push_budgeted(&mut out, &value_literal, budget)?;
    }
    push_budgeted(&mut out, " } }", budget)?;
    Ok(out)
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

    let mut budget = GeneratedBudget::new();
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
            &mut budget,
        )
        .map_err(|diag| attach_origin(diag, origin))?;
    }

    let mut existing_names: HashSet<String> = existing.keys().cloned().collect();
    existing_names.insert("_".to_string());
    existing_names.insert("_error".to_string());

    let (rewriter_edits, aborted) = {
        let mut rewriter = Rewriter {
            env_name: &env_name,
            existing_names: &existing_names,
            import_targets: &import_targets,
            unresolved_ctxt,
            budget: &mut budget,
            env_expr_cache: HashMap::new(),
            seen_edits: HashSet::new(),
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
        (rewriter.edits, rewriter.aborted)
    };
    if let Some(reason) = aborted {
        return Err(Diagnostic::new(REPL_SESSION_LIMIT, reason)
            .with_origin(origin.display_path.display().to_string()));
    }
    edits.extend(rewriter_edits);

    // Capture only the last nonempty top-level expression statement.
    let mut captured = false;
    let last_item = module.body.iter().rev().find(|item| !is_empty_item(item));
    if let Some(ModuleItem::Stmt(Stmt::Expr(expr_stmt))) = last_item {
        let (stmt_start, stmt_end) = span_bytes(expr_stmt);
        let (expr_start, expr_end) = span_bytes(&expr_stmt.expr);
        let expr_source = apply_edits_to_range(source, &edits, expr_start, expr_end, &mut budget)
            .map_err(|diag| attach_origin(diag, origin))?;
        edits.retain(|edit| !(edit.start >= stmt_start && edit.end <= stmt_end));
        let replacement = format_budgeted(
            &["const ", &result_name, " = (", &expr_source, ");"],
            &mut budget,
        )
        .map_err(|diag| attach_origin(diag, origin))?;
        edits.push(Edit {
            start: stmt_start,
            end: stmt_end,
            replacement,
        });
        captured = true;
    }

    let edited_body =
        apply_edits(source, &edits, &mut budget).map_err(|diag| attach_origin(diag, origin))?;
    let descriptors = render_bindings(&declarations, &published_imports, &mut budget)
        .map_err(|diag| attach_origin(diag, origin))?;
    let mut generated = String::new();
    for piece in [
        "export default async (",
        env_name.as_str(),
        ", ",
        helper_name.as_str(),
        ") => {\n",
    ] {
        push_budgeted(&mut generated, piece, &mut budget)
            .map_err(|diag| attach_origin(diag, origin))?;
    }
    if !prologue.is_empty() {
        push_budgeted(&mut generated, &prologue, &mut budget)
            .map_err(|diag| attach_origin(diag, origin))?;
        if !prologue.ends_with('\n') {
            push_budgeted(&mut generated, "\n", &mut budget)
                .map_err(|diag| attach_origin(diag, origin))?;
        }
    }
    push_budgeted(&mut generated, &edited_body, &mut budget)
        .map_err(|diag| attach_origin(diag, origin))?;
    push_budgeted(&mut generated, "\n;\n", &mut budget)
        .map_err(|diag| attach_origin(diag, origin))?;
    if !captured {
        for piece in ["const ", result_name.as_str(), " = void 0;\n"] {
            push_budgeted(&mut generated, piece, &mut budget)
                .map_err(|diag| attach_origin(diag, origin))?;
        }
    }
    for piece in [
        "return ",
        helper_name.as_str(),
        ".success(",
        result_name.as_str(),
        ", [",
        descriptors.as_str(),
        "]);\n};\n",
    ] {
        push_budgeted(&mut generated, piece, &mut budget)
            .map_err(|diag| attach_origin(diag, origin))?;
    }
    if generated.len() > REPL_MAX_GENERATED_BYTES {
        return Err(limit_diagnostic().with_origin(origin.display_path.display().to_string()));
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
        planner_token: 0,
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

fn is_direct_eval_callee(expr: &Expr) -> bool {
    match expr {
        Expr::Ident(ident) => ident.sym.as_ref() == "eval",
        Expr::Paren(paren) => is_direct_eval_callee(&paren.expr),
        _ => false,
    }
}

impl Visit for UnsupportedScanner {
    fn visit_decl(&mut self, node: &Decl) {
        if matches!(node, Decl::Using(_)) {
            self.found = Some("using declarations are not supported in the interactive shell");
            return;
        }
        node.visit_children_with(self);
    }

    fn visit_call_expr(&mut self, node: &deno_ast::swc::ast::CallExpr) {
        if let deno_ast::swc::ast::Callee::Expr(callee) = &node.callee
            && is_direct_eval_callee(callee)
        {
            self.found = Some("direct eval is not supported in the interactive shell");
            return;
        }
        node.visit_children_with(self);
    }

    fn visit_opt_call(&mut self, node: &deno_ast::swc::ast::OptCall) {
        if is_direct_eval_callee(&node.callee) {
            self.found = Some("direct eval is not supported in the interactive shell");
            return;
        }
        node.visit_children_with(self);
    }

    fn visit_return_stmt(&mut self, node: &deno_ast::swc::ast::ReturnStmt) {
        // A top-level return is rejected by the parser as a module early
        // error; nested return arguments still need scanning for direct eval.
        if let Some(arg) = &node.arg {
            arg.visit_with(self);
        }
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
    budget: &mut GeneratedBudget,
) -> Result<(), Diagnostic> {
    let _ = env_name;
    let spec = encode_literal_budgeted(&record.specifier, budget)?;
    let attrs = render_attrs_budgeted(&record.attrs, budget)?;
    if record.bindings.is_empty() {
        push_budgeted(prologue, "await import(", budget)?;
        push_budgeted(prologue, &spec, budget)?;
        push_budgeted(prologue, &attrs, budget)?;
        push_budgeted(prologue, ");\n", budget)?;
    } else {
        let module_local = fresh.fresh("m");
        push_budgeted(prologue, "const ", budget)?;
        push_budgeted(prologue, &module_local, budget)?;
        push_budgeted(prologue, " = await import(", budget)?;
        push_budgeted(prologue, &spec, budget)?;
        push_budgeted(prologue, &attrs, budget)?;
        push_budgeted(prologue, ");\n", budget)?;
        for binding in &record.bindings {
            match binding {
                ImportBindingSpec::Namespace { local_name, .. } => {
                    push_budgeted(prologue, helper_name, budget)?;
                    push_budgeted(prologue, ".requireNamespace(", budget)?;
                    push_budgeted(prologue, &module_local, budget)?;
                    push_budgeted(prologue, ");\n", budget)?;
                    push_budgeted(prologue, "const ", budget)?;
                    push_budgeted(prologue, local_name, budget)?;
                    push_budgeted(prologue, " = ", budget)?;
                    push_budgeted(prologue, &module_local, budget)?;
                    push_budgeted(prologue, ";\n", budget)?;
                    push_budgeted(prologue, "", budget)?;
                    published.insert(local_name.clone(), local_name.clone());
                }
                ImportBindingSpec::Default { local_name, .. } => {
                    let literal = encode_literal_budgeted("default", budget)?;
                    push_budgeted(prologue, helper_name, budget)?;
                    push_budgeted(prologue, ".requireExport(", budget)?;
                    push_budgeted(prologue, &module_local, budget)?;
                    push_budgeted(prologue, ", ", budget)?;
                    push_budgeted(prologue, &literal, budget)?;
                    push_budgeted(prologue, ");\n", budget)?;
                    let member_len = module_local.len() + literal.len() + 2;
                    budget.charge(member_len)?;
                    let mut member = String::with_capacity(member_len);
                    member.push_str(&module_local);
                    member.push('[');
                    member.push_str(&literal);
                    member.push(']');
                    budget.charge(member.len())?;
                    published.insert(local_name.clone(), member.clone());
                    targets.insert(
                        binding.local_id(),
                        ImportTarget {
                            member_expr: member,
                        },
                    );
                }
                ImportBindingSpec::Named {
                    local_name,
                    export_name,
                    ..
                } => {
                    let literal = encode_literal_budgeted(export_name, budget)?;
                    push_budgeted(prologue, helper_name, budget)?;
                    push_budgeted(prologue, ".requireExport(", budget)?;
                    push_budgeted(prologue, &module_local, budget)?;
                    push_budgeted(prologue, ", ", budget)?;
                    push_budgeted(prologue, &literal, budget)?;
                    push_budgeted(prologue, ");\n", budget)?;
                    let member_len = module_local.len() + literal.len() + 2;
                    budget.charge(member_len)?;
                    let mut member = String::with_capacity(member_len);
                    member.push_str(&module_local);
                    member.push('[');
                    member.push_str(&literal);
                    member.push(']');
                    budget.charge(member.len())?;
                    published.insert(local_name.clone(), member.clone());
                    targets.insert(
                        binding.local_id(),
                        ImportTarget {
                            member_expr: member,
                        },
                    );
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
    budget: &mut GeneratedBudget,
) -> Result<String, Diagnostic> {
    let mut out = String::new();
    for (index, declaration) in declarations.iter().enumerate() {
        if index > 0 {
            push_budgeted(&mut out, ", ", budget)?;
        }
        let name_literal = encode_literal_budgeted(&declaration.name, budget)?;
        push_budgeted(&mut out, "[", budget)?;
        push_budgeted(&mut out, &name_literal, budget)?;
        push_budgeted(&mut out, ", () => ", budget)?;
        if let Some(expression) = published_imports.get(&declaration.name) {
            push_budgeted(&mut out, expression, budget)?;
            push_budgeted(&mut out, ", undefined, false]", budget)?;
        } else if declaration.mutable {
            push_budgeted(&mut out, &declaration.name, budget)?;
            push_budgeted(&mut out, ", (fresh) => { ", budget)?;
            push_budgeted(&mut out, &declaration.name, budget)?;
            push_budgeted(&mut out, " = fresh; }, true]", budget)?;
        } else {
            push_budgeted(&mut out, &declaration.name, budget)?;
            push_budgeted(&mut out, ", undefined, true]", budget)?;
        }
    }
    Ok(out)
}

fn apply_edits(
    source: &str,
    edits: &[Edit],
    budget: &mut GeneratedBudget,
) -> Result<String, Diagnostic> {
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
        let Some(segment) = source.get(cursor..edit.start) else {
            return Err(Diagnostic::new(
                REPL_SYNTAX,
                "internal source edit span is not on UTF-8 boundaries",
            ));
        };
        push_budgeted(&mut out, segment, budget)?;
        push_budgeted(&mut out, &edit.replacement, budget)?;
        cursor = edit.end;
    }
    let Some(tail) = source.get(cursor..) else {
        return Err(Diagnostic::new(
            REPL_SYNTAX,
            "internal source edit span is not on UTF-8 boundaries",
        ));
    };
    push_budgeted(&mut out, tail, budget)?;
    Ok(out)
}

fn apply_edits_to_range(
    source: &str,
    edits: &[Edit],
    start: usize,
    end: usize,
    budget: &mut GeneratedBudget,
) -> Result<String, Diagnostic> {
    if start > end {
        return Err(Diagnostic::new(
            REPL_SYNTAX,
            "internal source range is reversed",
        ));
    }
    let Some(slice) = source.get(start..end) else {
        return Err(Diagnostic::new(
            REPL_SYNTAX,
            "internal source range is not on UTF-8 boundaries or out of range",
        ));
    };
    let mut inside: Vec<&Edit> = edits
        .iter()
        .filter(|edit| edit.start >= start && edit.end <= end)
        .collect();
    inside.sort_by_key(|edit| (edit.start, edit.end));
    let mut out = String::with_capacity(slice.len() + 32);
    let mut cursor = 0usize;
    for edit in inside {
        let rel_start = edit.start - start;
        let rel_end = edit.end - start;
        if rel_start < cursor || rel_start > rel_end || rel_end > slice.len() {
            return Err(Diagnostic::new(
                REPL_SYNTAX,
                "internal source edit overlap or out-of-range span",
            ));
        }
        let Some(segment) = slice.get(cursor..rel_start) else {
            return Err(Diagnostic::new(
                REPL_SYNTAX,
                "internal source edit span is not on UTF-8 boundaries",
            ));
        };
        push_budgeted(&mut out, segment, budget)?;
        push_budgeted(&mut out, &edit.replacement, budget)?;
        cursor = rel_end;
    }
    let Some(tail) = slice.get(cursor..) else {
        return Err(Diagnostic::new(
            REPL_SYNTAX,
            "internal source edit span is not on UTF-8 boundaries",
        ));
    };
    push_budgeted(&mut out, tail, budget)?;
    Ok(out)
}

struct Rewriter<'a> {
    env_name: &'a str,
    existing_names: &'a HashSet<String>,
    import_targets: &'a HashMap<deno_ast::swc::ast::Id, ImportTarget>,
    unresolved_ctxt: SyntaxContext,
    budget: &'a mut GeneratedBudget,
    env_expr_cache: HashMap<String, (String, String)>,
    seen_edits: HashSet<(usize, usize)>,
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

    fn abort_budget(&mut self) {
        if self.aborted.is_none() {
            self.aborted = Some("generated source exceeds 1 MiB");
        }
    }

    fn budget_charge(&mut self, bytes: usize) -> bool {
        if self.budget.charge(bytes).is_err() {
            self.abort_budget();
            false
        } else {
            true
        }
    }

    fn copy_text(&mut self, text: &str) -> Option<String> {
        if !self.budget_charge(text.len()) {
            return None;
        }
        Some(text.to_owned())
    }

    fn env_replacement(&mut self, name: &str, wrap_call: bool) -> Option<String> {
        if self.env_expr_cache.contains_key(name) {
            let len = self
                .env_expr_cache
                .get(name)
                .map(|(cell, read)| if wrap_call { read.len() } else { cell.len() })
                .unwrap_or(0);
            if !self.budget_charge(len) {
                return None;
            }
            let source = self
                .env_expr_cache
                .get(name)
                .map(|(cell, read)| {
                    if wrap_call {
                        read.clone()
                    } else {
                        cell.clone()
                    }
                })
                .expect("cache entry checked above");
            return Some(source);
        }
        let literal = match encode_literal_budgeted(name, self.budget) {
            Ok(literal) => literal,
            Err(_) => {
                self.abort_budget();
                return None;
            }
        };
        let cell_len = self.env_name.len() + literal.len() + 2;
        if !self.budget_charge(cell_len) {
            return None;
        }
        let mut cell = String::with_capacity(cell_len);
        cell.push_str(self.env_name);
        cell.push('[');
        cell.push_str(&literal);
        cell.push(']');
        let read_len = cell.len() + 3;
        if !self.budget_charge(read_len) {
            return None;
        }
        let mut read = String::with_capacity(read_len);
        read.push_str("(0, ");
        read.push_str(&cell);
        read.push(')');
        if !self.budget_charge(cell.len().saturating_add(read.len())) {
            return None;
        }
        let cached_cell = cell.clone();
        let cached_read = read.clone();
        self.env_expr_cache
            .insert(name.to_owned(), (cached_cell, cached_read));
        Some(if wrap_call { read } else { cell })
    }

    fn read_replacement(&mut self, ident: &Ident) -> Option<String> {
        let key = (ident.sym.clone(), ident.ctxt);
        if let Some(target) = self.import_targets.get(&key) {
            let len = target.member_expr.len() + 5;
            if self.budget.charge(len).is_err() {
                self.abort_budget();
                return None;
            }
            let mut out = String::with_capacity(len);
            out.push_str("(0, ");
            out.push_str(&target.member_expr);
            out.push(')');
            return Some(out);
        }
        if ident.ctxt == self.unresolved_ctxt && self.existing_names.contains(ident.sym.as_ref()) {
            return self.env_replacement(ident.sym.as_ref(), true);
        }
        None
    }

    fn write_replacement(&mut self, ident: &Ident) -> Option<String> {
        let key = (ident.sym.clone(), ident.ctxt);
        if let Some(target) = self.import_targets.get(&key) {
            return self.copy_text(&target.member_expr);
        }
        if ident.ctxt == self.unresolved_ctxt && self.existing_names.contains(ident.sym.as_ref()) {
            return self.env_replacement(ident.sym.as_ref(), false);
        }
        None
    }

    fn edit_ident(&mut self, ident: &Ident, replacement: String) {
        let (start, end) = ident_span(ident);
        if !self.seen_edits.insert((start, end)) {
            return;
        }
        self.edits.push(Edit {
            start,
            end,
            replacement,
        });
    }

    fn edit_shorthand(&mut self, ident: &Ident, replacement: &str) {
        let (start, end) = ident_span(ident);
        if self.seen_edits.contains(&(start, end)) {
            return;
        }
        let total = ident.sym.len() + 2 + replacement.len();
        if !self.budget_charge(total) {
            return;
        }
        let mut out = String::with_capacity(total);
        out.push_str(ident.sym.as_ref());
        out.push_str(": ");
        out.push_str(replacement);
        self.seen_edits.insert((start, end));
        self.edits.push(Edit {
            start,
            end,
            replacement: out,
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
                        self.edit_shorthand(&assign.key.id, &replacement);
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
                    self.edit_shorthand(ident, &replacement);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_edits_rejects_invalid_boundaries_without_panicking() {
        let mut budget = GeneratedBudget::new();
        let source = "é";
        let bad_edit = Edit {
            start: 1,
            end: 2,
            replacement: "x".to_string(),
        };
        assert!(apply_edits(source, &[bad_edit], &mut budget).is_err());
        let reversed = Edit {
            start: 2,
            end: 1,
            replacement: "x".to_string(),
        };
        assert!(apply_edits(source, &[reversed], &mut budget).is_err());
        let mut budget = GeneratedBudget::new();
        assert!(apply_edits_to_range(source, &[], 1, 2, &mut budget).is_err());
    }
}
