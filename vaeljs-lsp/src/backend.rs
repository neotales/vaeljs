//! Type-checker backend trait and built-in VaelJS language analysis.
//!
//! [`TypeCheckerBackend`] decouples the JSON-RPC [`crate::server::LspServer`]
//! from semantic analysis so custom backends can be plugged in later while
//! [`VaelBuiltinBackend`] delivers diagnostics, hover, completions, and
//! go-to-definition powered by `deno_ast`, `vaeljs-dts`, `vaeljs-manifest`,
//! `vaeljs-module-policy`, and `vaeljs-node-core`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use deno_ast::diagnostics::Diagnostic as _;
use deno_ast::swc::ast::{
    BlockStmtOrExpr, Callee, Decl, ExportSpecifier, Expr, ImportSpecifier, Lit, ModuleDecl,
    ModuleExportName, Stmt, VarDeclOrExpr,
};
use deno_ast::{MediaType, ParseParams, SourceRangedForSpanned, StartSourcePos, parse_module};
use url::Url;
use vaeljs_dts::Profile;
use vaeljs_manifest::{
    DiscoveredManifest, Exports, ImportResolver, MAX_DISCOVERY_DEPTH, Manifest, ResolvedImport,
    Workspace, discover_manifest,
};
use vaeljs_module_policy::typescript::strip as strip_typescript;
use vaeljs_module_policy::{is_path_specifier, module_format};
use vaeljs_node_core::canonical::{is_known_bare_node_module, is_supported_node_module};

use crate::dts_index::{DtsIndex, ExportedSymbol, ModuleDoc, SymbolKind};
use crate::protocol::{
    CompletionItem, CompletionItemKind, CompletionList, Diagnostic, DiagnosticSeverity, Hover,
    LineIndex, Location, MarkupContent, Position, Range,
};

const DIAGNOSTIC_SOURCE: &str = "vaeljs";

/// Maximum delimiter nesting depth permitted before invoking `deno_ast` so
/// deeply nested inputs cannot exhaust the parser call stack.
pub const MAX_SYNTAX_NESTING_DEPTH: usize = 128;

/// Maximum AST recursion depth when walking statements/expressions for dynamic
/// imports.
pub const MAX_AST_DEPTH: usize = 128;

/// Maximum number of diagnostics emitted for any single document.
pub const MAX_DIAGNOSTICS_PER_DOC: usize = 512;

/// Maximum input byte length considered when computing Levenshtein suggestions.
const MAX_EDIT_DISTANCE_INPUT_BYTES: usize = 256;

/// Configuration options for [`VaelBuiltinBackend`] and [`crate::LspServer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspOptions {
    /// Declaration profile (`V8` or `Lite`) used for built-in diagnostics,
    /// hover, completions, and go-to-definition.
    pub profile: Profile,
    /// Whether `node:*` compatibility modules are enabled (`false` for
    /// `--no-node-compat`).
    pub node_compat: bool,
    /// Whether `vael.jsonc` manifest discovery is disabled (`--no-config`).
    pub no_config: bool,
    /// Explicit `vael.jsonc` manifest path (`--config <path>`).
    pub config_path: Option<PathBuf>,
    /// Explicit project/workspace root directory (`--project <dir>`).
    pub project_root: Option<PathBuf>,
}

impl Default for LspOptions {
    fn default() -> Self {
        Self {
            profile: Profile::V8,
            node_compat: true,
            no_config: false,
            config_path: None,
            project_root: None,
        }
    }
}

/// Snapshot of an open document passed to [`TypeCheckerBackend`] queries.
#[derive(Debug, Clone, Copy)]
pub struct DocumentContext<'a> {
    /// Document URI (typically `file:///...`).
    pub uri: &'a str,
    /// Client-supplied LSP language identifier (`"typescript"`, `"javascript"`, ...).
    pub language_id: &'a str,
    /// Full UTF-8 source text of the document.
    pub text: &'a str,
    /// Canonicalized workspace root directories supplied at `initialize` or via
    /// `--project`.
    pub workspace_roots: &'a [PathBuf],
}

/// Pluggable language analysis backend for [`crate::server::LspServer`].
pub trait TypeCheckerBackend {
    /// Computes diagnostics for `doc`.
    fn diagnostics(&self, doc: &DocumentContext<'_>) -> Vec<Diagnostic>;

    /// Computes hover documentation at `position`, if available.
    fn hover(&self, doc: &DocumentContext<'_>, position: Position) -> Option<Hover>;

    /// Computes completion items at `position`.
    fn completions(&self, doc: &DocumentContext<'_>, position: Position) -> CompletionList;

    /// Computes the definition location for the symbol or specifier at `position`.
    fn definition(&self, doc: &DocumentContext<'_>, position: Position) -> Option<Location>;

    /// Clears any cached manifest/workspace resolution state (for example on
    /// `textDocument/didSave`).
    fn invalidate_manifest_cache(&self) {}

    /// Returns additional canonical workspace root directories configured on
    /// the backend (for example via `--project`).
    fn initial_workspace_roots(&self) -> Vec<PathBuf> {
        Vec::new()
    }
}

#[derive(Debug, Clone)]
struct CachedManifest {
    manifest_path: Option<PathBuf>,
    mtime: Option<SystemTime>,
    ctx: ManifestContext,
}

/// Built-in VaelJS backend using `deno_ast`, `vaeljs-dts`, `vaeljs-manifest`,
/// `vaeljs-module-policy`, and `vaeljs-node-core`.
#[derive(Debug)]
pub struct VaelBuiltinBackend {
    dts_index: DtsIndex,
    options: LspOptions,
    canonical_project_root: Option<PathBuf>,
    manifest_cache: Mutex<HashMap<PathBuf, CachedManifest>>,
}

impl Default for VaelBuiltinBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl VaelBuiltinBackend {
    /// Creates a new [`VaelBuiltinBackend`] with default [`LspOptions`] (`Profile::V8`).
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(LspOptions::default())
    }

    /// Creates a new [`VaelBuiltinBackend`] configured with `options`.
    #[must_use]
    pub fn with_options(options: LspOptions) -> Self {
        let canonical_project_root = options
            .project_root
            .as_deref()
            .and_then(|p| std::fs::canonicalize(p).ok());
        let dts_index = DtsIndex::build(options.profile);
        Self {
            dts_index,
            options,
            canonical_project_root,
            manifest_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Returns a reference to the embedded declaration index.
    #[must_use]
    pub fn dts_index(&self) -> &DtsIndex {
        &self.dts_index
    }

    /// Returns the active [`LspOptions`].
    #[must_use]
    pub fn options(&self) -> &LspOptions {
        &self.options
    }

    fn load_manifest_context(
        &self,
        doc_path: Option<&Path>,
        workspace_roots: &[PathBuf],
    ) -> ManifestContext {
        if self.options.no_config {
            return ManifestContext::default();
        }

        if let Some(explicit_path) = &self.options.config_path {
            let scope_key = explicit_path.clone();
            let current_mtime = file_mtime(explicit_path);
            if let Ok(cache) = self.manifest_cache.lock()
                && let Some(entry) = cache.get(&scope_key)
                && entry.mtime == current_mtime
            {
                return entry.ctx.clone();
            }
            let ctx = load_explicit_manifest(explicit_path).unwrap_or_default();
            if let Ok(mut cache) = self.manifest_cache.lock() {
                cache.insert(
                    scope_key,
                    CachedManifest {
                        manifest_path: Some(explicit_path.clone()),
                        mtime: current_mtime,
                        ctx: ctx.clone(),
                    },
                );
            }
            return ctx;
        }

        let Some((scope_dir, stop_dir)) = resolve_manifest_scope(doc_path, workspace_roots) else {
            return ManifestContext::default();
        };

        if let Ok(cache) = self.manifest_cache.lock()
            && let Some(entry) = cache.get(&scope_dir)
        {
            let mtime_matches = match &entry.manifest_path {
                Some(path) => file_mtime(path) == entry.mtime,
                None => !scope_dir.join(vaeljs_manifest::MANIFEST_FILE_NAME).exists(),
            };
            if mtime_matches {
                return entry.ctx.clone();
            }
        }

        let (manifest_path, ctx) = try_load_manifest_in_scope(doc_path, &scope_dir, &stop_dir);
        let mtime = manifest_path.as_deref().and_then(file_mtime);
        if let Ok(mut cache) = self.manifest_cache.lock() {
            cache.insert(
                scope_dir,
                CachedManifest {
                    manifest_path,
                    mtime,
                    ctx: ctx.clone(),
                },
            );
        }
        ctx
    }
}

impl TypeCheckerBackend for VaelBuiltinBackend {
    fn invalidate_manifest_cache(&self) {
        if let Ok(mut cache) = self.manifest_cache.lock() {
            cache.clear();
        }
    }

    fn initial_workspace_roots(&self) -> Vec<PathBuf> {
        self.canonical_project_root.iter().cloned().collect()
    }

    fn diagnostics(&self, doc: &DocumentContext<'_>) -> Vec<Diagnostic> {
        let Some(media_type) = detect_media_type(doc.uri, doc.language_id) else {
            if !self.options.no_config && is_vael_manifest_uri(doc.uri) {
                return validate_manifest_document(doc.text);
            }
            return Vec::new();
        };

        let line_index = LineIndex::new(doc.text);
        let doc_path = uri_to_file_path(doc.uri);
        let doc_dir = doc_path.as_deref().and_then(Path::parent);
        let allowed_roots = allowed_workspace_roots(doc_path.as_deref(), doc.workspace_roots);
        let manifest_ctx = self.load_manifest_context(doc_path.as_deref(), doc.workspace_roots);

        let mut diagnostics = Vec::new();
        let analyzed = analyze_document(doc.uri, media_type, doc.text, &line_index);
        diagnostics.extend(analyzed.syntax_diagnostics);

        for site in &analyzed.imports {
            if diagnostics.len() >= MAX_DIAGNOSTICS_PER_DOC {
                break;
            }
            self.validate_import_site(
                site,
                doc_dir,
                &allowed_roots,
                &manifest_ctx,
                &mut diagnostics,
            );
        }

        diagnostics.truncate(MAX_DIAGNOSTICS_PER_DOC);
        diagnostics
    }

    fn hover(&self, doc: &DocumentContext<'_>, position: Position) -> Option<Hover> {
        let media_type = detect_media_type(doc.uri, doc.language_id)?;
        let line_index = LineIndex::new(doc.text);
        let offset = line_index.position_to_offset(doc.text, position);
        let analyzed = analyze_document(doc.uri, media_type, doc.text, &line_index);

        // 1. Check if cursor is on an import/export specifier string literal.
        for site in &analyzed.imports {
            if offset >= site.specifier_span.0 && offset <= site.specifier_span.1 {
                if !self.options.node_compat && site.specifier.starts_with("node:") {
                    return None;
                }
                let mod_doc = self.dts_index.module(&site.specifier)?;
                return Some(Hover {
                    contents: MarkupContent::markdown(format_module_hover(mod_doc)),
                    range: Some(span_to_range(
                        &line_index,
                        doc.text,
                        site.specifier_span.0,
                        site.specifier_span.1,
                    )),
                });
            }
        }

        // 2. Check if cursor is on a specifier inside an import clause (`import { a as b }`).
        for site in &analyzed.imports {
            if let ImportSiteKind::Import { specifiers } = &site.kind {
                for spec in specifiers {
                    let hit_imported = spec
                        .imported_span
                        .is_some_and(|(s, e)| offset >= s && offset <= e);
                    let hit_local = offset >= spec.local_span.0 && offset <= spec.local_span.1;
                    if hit_imported || hit_local {
                        let range = if hit_imported {
                            let (s, e) = spec.imported_span.unwrap_or(spec.local_span);
                            span_to_range(&line_index, doc.text, s, e)
                        } else {
                            span_to_range(
                                &line_index,
                                doc.text,
                                spec.local_span.0,
                                spec.local_span.1,
                            )
                        };
                        return self.hover_for_binding(&site.specifier, &spec.target, Some(range));
                    }
                }
            }
        }

        // 3. Check identifier usage at cursor offset.
        if let Some((target, span)) =
            resolve_identifier_at_offset(doc.text, offset, &analyzed.bindings)
        {
            let range = span_to_range(&line_index, doc.text, span.0, span.1);
            return self.hover_for_binding(&target.module_specifier, &target.kind, Some(range));
        }

        None
    }

    fn completions(&self, doc: &DocumentContext<'_>, position: Position) -> CompletionList {
        if detect_media_type(doc.uri, doc.language_id).is_none() {
            return CompletionList {
                is_incomplete: false,
                items: Vec::new(),
            };
        }

        let line_index = LineIndex::new(doc.text);
        let offset = line_index.position_to_offset(doc.text, position);
        let doc_path = uri_to_file_path(doc.uri);
        let manifest_ctx = self.load_manifest_context(doc_path.as_deref(), doc.workspace_roots);

        if let Some(prefix) = detect_module_specifier_completion(doc.text, offset) {
            return CompletionList {
                is_incomplete: false,
                items: self.complete_module_specifiers(&prefix, &manifest_ctx),
            };
        }

        if let Some((specifier, prefix)) = detect_named_import_completion(doc.text, offset) {
            return CompletionList {
                is_incomplete: false,
                items: self.complete_named_exports(&specifier, &prefix),
            };
        }

        CompletionList {
            is_incomplete: false,
            items: Vec::new(),
        }
    }

    fn definition(&self, doc: &DocumentContext<'_>, position: Position) -> Option<Location> {
        let media_type = detect_media_type(doc.uri, doc.language_id)?;
        let line_index = LineIndex::new(doc.text);
        let offset = line_index.position_to_offset(doc.text, position);
        let doc_path = uri_to_file_path(doc.uri);
        let doc_dir = doc_path.as_deref().and_then(Path::parent);
        let allowed_roots = allowed_workspace_roots(doc_path.as_deref(), doc.workspace_roots);
        let manifest_ctx = self.load_manifest_context(doc_path.as_deref(), doc.workspace_roots);
        let analyzed = analyze_document(doc.uri, media_type, doc.text, &line_index);

        // 1. Cursor inside module specifier string literal.
        for site in &analyzed.imports {
            if offset >= site.specifier_span.0 && offset <= site.specifier_span.1 {
                return self.definition_for_specifier(
                    &site.specifier,
                    doc_path.as_deref(),
                    doc_dir,
                    &allowed_roots,
                    doc.workspace_roots,
                    &manifest_ctx,
                );
            }
        }

        // 2. Cursor inside import specifier (`import { foo as bar } from "vael:..."`).
        for site in &analyzed.imports {
            if let ImportSiteKind::Import { specifiers } = &site.kind {
                for spec in specifiers {
                    let hit_imported = spec
                        .imported_span
                        .is_some_and(|(s, e)| offset >= s && offset <= e);
                    let hit_local = offset >= spec.local_span.0 && offset <= spec.local_span.1;
                    if hit_imported || hit_local {
                        return self.definition_for_binding(
                            &site.specifier,
                            &spec.target,
                            doc_path.as_deref(),
                            &allowed_roots,
                            doc.workspace_roots,
                        );
                    }
                }
            }
        }

        // 3. Cursor on usage identifier in document body.
        if let Some((target, _span)) =
            resolve_identifier_at_offset(doc.text, offset, &analyzed.bindings)
        {
            return self.definition_for_binding(
                &target.module_specifier,
                &target.kind,
                doc_path.as_deref(),
                &allowed_roots,
                doc.workspace_roots,
            );
        }

        None
    }
}

impl VaelBuiltinBackend {
    fn validate_import_site(
        &self,
        site: &ImportSite,
        doc_dir: Option<&Path>,
        allowed_roots: &[PathBuf],
        manifest_ctx: &ManifestContext,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let spec = site.specifier.as_str();

        if let Some((scheme, rest)) = spec.split_once(':') {
            if scheme.eq_ignore_ascii_case("vael") {
                if scheme != "vael" {
                    diagnostics.push(Diagnostic {
                        range: site.specifier_range,
                        severity: Some(DiagnosticSeverity::Error),
                        code: Some("non-canonical-builtin-scheme".to_owned()),
                        source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                        message: format!(
                            "Non-canonical VaelJS built-in specifier \"{spec}\"; built-in schemes must be lowercase (use \"vael:{rest}\")"
                        ),
                    });
                    return;
                }
                let Some(mod_doc) = self.dts_index.module(spec) else {
                    let suggestion = suggest_closest(spec, self.dts_index.vael_specifiers(), 3)
                        .map(|best| format!("; did you mean \"{best}\"?"))
                        .unwrap_or_default();
                    diagnostics.push(Diagnostic {
                        range: site.specifier_range,
                        severity: Some(DiagnosticSeverity::Error),
                        code: Some("unknown-vael-module".to_owned()),
                        source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                        message: format!("Unknown VaelJS built-in module \"{spec}\"{suggestion}"),
                    });
                    return;
                };
                validate_module_members(site, mod_doc, diagnostics);
                return;
            }

            if scheme.eq_ignore_ascii_case("node") {
                if scheme != "node" {
                    diagnostics.push(Diagnostic {
                        range: site.specifier_range,
                        severity: Some(DiagnosticSeverity::Error),
                        code: Some("non-canonical-builtin-scheme".to_owned()),
                        source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                        message: format!(
                            "Non-canonical Node.js built-in specifier \"{spec}\"; built-in schemes must be lowercase (use \"node:{rest}\")"
                        ),
                    });
                    return;
                }
                if !self.options.node_compat {
                    diagnostics.push(Diagnostic {
                        range: site.specifier_range,
                        severity: Some(DiagnosticSeverity::Error),
                        code: Some("node-compat-disabled".to_owned()),
                        source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                        message: "Node.js built-in modules are disabled (--no-node-compat)"
                            .to_owned(),
                    });
                    return;
                }
                if is_supported_node_module(spec)
                    && let Some(mod_doc) = self.dts_index.module(spec)
                {
                    validate_module_members(site, mod_doc, diagnostics);
                    return;
                }
                let message = unsupported_node_message(spec, &self.dts_index);
                diagnostics.push(Diagnostic {
                    range: site.specifier_range,
                    severity: Some(DiagnosticSeverity::Error),
                    code: Some("unsupported-node-module".to_owned()),
                    source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                    message,
                });
                return;
            }
        }

        if is_path_specifier(spec) {
            let clean_spec = strip_query_and_fragment(spec);
            let target_path = Path::new(clean_spec);
            if let Err(reason) = module_format(target_path)
                && !(site.is_type_only && is_declaration_ext(target_path))
            {
                diagnostics.push(Diagnostic {
                    range: site.specifier_range,
                    severity: Some(DiagnosticSeverity::Error),
                    code: Some("forbidden-module-extension".to_owned()),
                    source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                    message: reason,
                });
                return;
            }
            if let Some(dir) = doc_dir
                && dir.is_dir()
                && !allowed_roots.is_empty()
            {
                let resolved = if target_path.is_absolute() {
                    target_path.to_path_buf()
                } else {
                    dir.join(target_path)
                };
                match canonicalize_contained(&resolved, allowed_roots) {
                    Containment::Inside(canon_target) => {
                        if std::fs::symlink_metadata(&canon_target).is_err() {
                            diagnostics.push(Diagnostic {
                                range: site.specifier_range,
                                severity: Some(DiagnosticSeverity::Error),
                                code: Some("missing-relative-import".to_owned()),
                                source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                                message: format!("Cannot find module \"{spec}\""),
                            });
                        }
                    }
                    Containment::Escapes => {
                        diagnostics.push(Diagnostic {
                            range: site.specifier_range,
                            severity: Some(DiagnosticSeverity::Error),
                            code: Some("workspace-escape".to_owned()),
                            source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                            message: format!(
                                "Import \"{spec}\" resolves outside the workspace boundary"
                            ),
                        });
                    }
                    Containment::MissingInside => {
                        diagnostics.push(Diagnostic {
                            range: site.specifier_range,
                            severity: Some(DiagnosticSeverity::Error),
                            code: Some("missing-relative-import".to_owned()),
                            source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                            message: format!("Cannot find module \"{spec}\""),
                        });
                    }
                }
            }
            return;
        }

        if let Some(resolver) = &manifest_ctx.resolver {
            match resolver.resolve(spec) {
                Ok(ResolvedImport::Local(local_path)) => {
                    if let Err(reason) = module_format(&local_path)
                        && !(site.is_type_only && is_declaration_ext(&local_path))
                    {
                        diagnostics.push(Diagnostic {
                            range: site.specifier_range,
                            severity: Some(DiagnosticSeverity::Error),
                            code: Some("forbidden-module-extension".to_owned()),
                            source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                            message: reason,
                        });
                        return;
                    }
                    if resolver.root_dir().is_dir() && !allowed_roots.is_empty() {
                        match canonicalize_contained(&local_path, allowed_roots) {
                            Containment::Inside(canon_target) => {
                                if std::fs::symlink_metadata(&canon_target).is_err() {
                                    diagnostics.push(Diagnostic {
                                        range: site.specifier_range,
                                        severity: Some(DiagnosticSeverity::Error),
                                        code: Some("missing-mapped-import".to_owned()),
                                        source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                                        message: format!(
                                            "Mapped import \"{spec}\" points to a missing file"
                                        ),
                                    });
                                }
                            }
                            Containment::Escapes => {
                                diagnostics.push(Diagnostic {
                                    range: site.specifier_range,
                                    severity: Some(DiagnosticSeverity::Error),
                                    code: Some("workspace-escape".to_owned()),
                                    source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                                    message: format!(
                                        "Mapped import \"{spec}\" resolves outside the workspace boundary"
                                    ),
                                });
                            }
                            Containment::MissingInside => {
                                diagnostics.push(Diagnostic {
                                    range: site.specifier_range,
                                    severity: Some(DiagnosticSeverity::Error),
                                    code: Some("missing-mapped-import".to_owned()),
                                    source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                                    message: format!(
                                        "Mapped import \"{spec}\" points to a missing file"
                                    ),
                                });
                            }
                        }
                    }
                    return;
                }
                Ok(ResolvedImport::Specifier(_) | ResolvedImport::Builtin(_)) => return,
                Err(err) => {
                    diagnostics.push(Diagnostic {
                        range: site.specifier_range,
                        severity: Some(DiagnosticSeverity::Error),
                        code: Some("invalid-manifest-import".to_owned()),
                        source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                        message: err.to_string(),
                    });
                    return;
                }
                Ok(ResolvedImport::Unmapped) => {}
            }
        }

        if is_known_bare_node_module(spec) {
            let vael_alt = match spec {
                "sqlite" => "db",
                "test" | "test/reporters" => "test",
                _ => spec,
            };
            diagnostics.push(Diagnostic {
                range: site.specifier_range,
                severity: Some(DiagnosticSeverity::Error),
                code: Some("bare-node-specifier".to_owned()),
                source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                message: format!(
                    "Bare Node.js built-in module \"{spec}\" is not resolved automatically; use \"node:{spec}\" or \"vael:{vael_alt}\""
                ),
            });
        }
    }

    fn hover_for_binding(
        &self,
        module_specifier: &str,
        kind: &BindingKind,
        range: Option<Range>,
    ) -> Option<Hover> {
        if !self.options.node_compat && module_specifier.starts_with("node:") {
            return None;
        }
        let mod_doc = self.dts_index.module(module_specifier)?;
        let markdown = match kind {
            BindingKind::Named(name) => {
                let sym = mod_doc.symbols.get(name)?;
                format_symbol_hover(sym)
            }
            BindingKind::Default => {
                if let Some(def) = &mod_doc.default_export {
                    format_default_hover(
                        mod_doc,
                        &def.signature,
                        def.doc.as_deref(),
                        def.since.as_deref(),
                    )
                } else if mod_doc.has_default {
                    format_module_hover(mod_doc)
                } else {
                    return None;
                }
            }
            BindingKind::Namespace => format_module_hover(mod_doc),
        };
        Some(Hover {
            contents: MarkupContent::markdown(markdown),
            range,
        })
    }

    fn complete_module_specifiers(
        &self,
        prefix: &str,
        manifest_ctx: &ManifestContext,
    ) -> Vec<CompletionItem> {
        let mut items = Vec::new();
        for mod_doc in self.dts_index.modules().values() {
            if !self.options.node_compat && mod_doc.specifier.starts_with("node:") {
                continue;
            }
            if !prefix.is_empty() && !mod_doc.specifier.starts_with(prefix) {
                continue;
            }
            let detail = if mod_doc.specifier.starts_with("vael:") {
                "VaelJS built-in module"
            } else {
                "Node.js compatibility module"
            };
            items.push(CompletionItem {
                label: mod_doc.specifier.clone(),
                kind: Some(CompletionItemKind::Module),
                detail: Some(detail.to_owned()),
                documentation: Some(MarkupContent::markdown(format_module_hover(mod_doc))),
                insert_text: None,
            });
        }

        for (key, target) in &manifest_ctx.import_keys {
            if !prefix.is_empty() && !key.starts_with(prefix) {
                continue;
            }
            items.push(CompletionItem {
                label: key.clone(),
                kind: Some(CompletionItemKind::Module),
                detail: Some(format!("vael.jsonc import -> {target}")),
                documentation: None,
                insert_text: None,
            });
        }

        for pkg in &manifest_ctx.workspace_packages {
            if !prefix.is_empty() && !pkg.starts_with(prefix) {
                continue;
            }
            items.push(CompletionItem {
                label: pkg.clone(),
                kind: Some(CompletionItemKind::Module),
                detail: Some("Workspace package".to_owned()),
                documentation: None,
                insert_text: None,
            });
        }

        items
    }

    fn complete_named_exports(&self, specifier: &str, prefix: &str) -> Vec<CompletionItem> {
        if !self.options.node_compat && specifier.starts_with("node:") {
            return Vec::new();
        }
        let Some(mod_doc) = self.dts_index.module(specifier) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for sym in mod_doc.symbols.values() {
            if !prefix.is_empty() && !sym.name.starts_with(prefix) {
                continue;
            }
            let kind = match sym.kind {
                SymbolKind::Function => CompletionItemKind::Function,
                SymbolKind::Class => CompletionItemKind::Class,
                SymbolKind::Constant => CompletionItemKind::Constant,
                SymbolKind::Interface => CompletionItemKind::Interface,
                SymbolKind::Type => CompletionItemKind::TypeParameter,
            };
            items.push(CompletionItem {
                label: sym.name.clone(),
                kind: Some(kind),
                detail: Some(sym.signature.clone()),
                documentation: Some(MarkupContent::markdown(format_symbol_hover(sym))),
                insert_text: None,
            });
        }
        items
    }

    fn definition_for_specifier(
        &self,
        specifier: &str,
        doc_path: Option<&Path>,
        doc_dir: Option<&Path>,
        allowed_roots: &[PathBuf],
        workspace_roots: &[PathBuf],
        manifest_ctx: &ManifestContext,
    ) -> Option<Location> {
        if let Some(mod_doc) = self.dts_index.module(specifier) {
            if !self.options.node_compat && specifier.starts_with("node:") {
                return None;
            }
            let dts_file =
                find_materialized_dts(doc_path, allowed_roots, workspace_roots, &mod_doc.dts_path)?;
            let uri = Url::from_file_path(&dts_file).ok()?.to_string();
            let pos = Position::new(mod_doc.line, mod_doc.character);
            return Some(Location {
                uri,
                range: Range::new(pos, pos),
            });
        }

        if is_path_specifier(specifier) {
            if allowed_roots.is_empty() {
                return None;
            }
            let dir = doc_dir?;
            let clean = strip_query_and_fragment(specifier);
            let candidate = if Path::new(clean).is_absolute() {
                PathBuf::from(clean)
            } else {
                dir.join(clean)
            };
            if let Containment::Inside(target) = canonicalize_contained(&candidate, allowed_roots)
                && std::fs::symlink_metadata(&target).is_ok()
            {
                let uri = Url::from_file_path(&target).ok()?.to_string();
                return Some(Location {
                    uri,
                    range: Range::new(Position::new(0, 0), Position::new(0, 0)),
                });
            }
            return None;
        }

        if !allowed_roots.is_empty()
            && let Some(resolver) = &manifest_ctx.resolver
            && let Ok(ResolvedImport::Local(path)) = resolver.resolve(specifier)
            && let Containment::Inside(target) = canonicalize_contained(&path, allowed_roots)
            && std::fs::symlink_metadata(&target).is_ok()
        {
            let uri = Url::from_file_path(&target).ok()?.to_string();
            return Some(Location {
                uri,
                range: Range::new(Position::new(0, 0), Position::new(0, 0)),
            });
        }

        None
    }

    fn definition_for_binding(
        &self,
        module_specifier: &str,
        kind: &BindingKind,
        doc_path: Option<&Path>,
        allowed_roots: &[PathBuf],
        workspace_roots: &[PathBuf],
    ) -> Option<Location> {
        if !self.options.node_compat && module_specifier.starts_with("node:") {
            return None;
        }
        let mod_doc = self.dts_index.module(module_specifier)?;
        let (dts_path, line, ch, len_utf16) = match kind {
            BindingKind::Named(name) => {
                let sym = mod_doc.symbols.get(name)?;
                (
                    &sym.dts_path,
                    sym.line,
                    sym.character,
                    sym.name.encode_utf16().count() as u32,
                )
            }
            BindingKind::Default => {
                if let Some(def) = &mod_doc.default_export {
                    (&def.dts_path, def.line, def.character, 0)
                } else {
                    (&mod_doc.dts_path, mod_doc.line, mod_doc.character, 0)
                }
            }
            BindingKind::Namespace => (&mod_doc.dts_path, mod_doc.line, mod_doc.character, 0),
        };
        let dts_file = find_materialized_dts(doc_path, allowed_roots, workspace_roots, dts_path)?;
        let uri = Url::from_file_path(&dts_file).ok()?.to_string();
        Some(Location {
            uri,
            range: Range::new(Position::new(line, ch), Position::new(line, ch + len_utf16)),
        })
    }
}

fn validate_module_members(
    site: &ImportSite,
    mod_doc: &ModuleDoc,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match &site.kind {
        ImportSiteKind::Import { specifiers } => {
            for spec in specifiers {
                match &spec.target {
                    BindingKind::Default => {
                        if !mod_doc.has_default {
                            diagnostics.push(Diagnostic {
                                range: spec.local_range,
                                severity: Some(DiagnosticSeverity::Error),
                                code: Some("missing-default-export".to_owned()),
                                source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                                message: format!(
                                    "Module \"{}\" has no default export",
                                    mod_doc.specifier
                                ),
                            });
                        }
                    }
                    BindingKind::Named(name) => {
                        if !mod_doc.symbols.contains_key(name) {
                            let suggestion = suggest_closest(
                                name,
                                mod_doc.symbols.keys().map(String::as_str),
                                3,
                            )
                            .map(|best| format!("; did you mean \"{best}\"?"))
                            .unwrap_or_default();
                            diagnostics.push(Diagnostic {
                                range: spec.imported_range.unwrap_or(spec.local_range),
                                severity: Some(DiagnosticSeverity::Error),
                                code: Some("unknown-named-export".to_owned()),
                                source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                                message: format!(
                                    "Module \"{}\" has no exported member \"{name}\"{suggestion}",
                                    mod_doc.specifier
                                ),
                            });
                        }
                    }
                    BindingKind::Namespace => {}
                }
            }
        }
        ImportSiteKind::ExportNamed { specifiers } => {
            for spec in specifiers {
                if spec.orig_name == "default" {
                    if !mod_doc.has_default {
                        diagnostics.push(Diagnostic {
                            range: spec.orig_range,
                            severity: Some(DiagnosticSeverity::Error),
                            code: Some("missing-default-export".to_owned()),
                            source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                            message: format!(
                                "Module \"{}\" has no default export",
                                mod_doc.specifier
                            ),
                        });
                    }
                } else if !mod_doc.symbols.contains_key(&spec.orig_name) {
                    let suggestion = suggest_closest(
                        &spec.orig_name,
                        mod_doc.symbols.keys().map(String::as_str),
                        3,
                    )
                    .map(|best| format!("; did you mean \"{best}\"?"))
                    .unwrap_or_default();
                    diagnostics.push(Diagnostic {
                        range: spec.orig_range,
                        severity: Some(DiagnosticSeverity::Error),
                        code: Some("unknown-named-export".to_owned()),
                        source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                        message: format!(
                            "Module \"{}\" has no exported member \"{}\"{suggestion}",
                            mod_doc.specifier, spec.orig_name
                        ),
                    });
                }
            }
        }
        ImportSiteKind::Other => {}
    }
}

fn unsupported_node_message(specifier: &str, dts_index: &DtsIndex) -> String {
    match specifier {
        "node:sqlite" => {
            "Unsupported Node.js module \"node:sqlite\"; use \"vael:db\" for SQLite and SQL databases"
                .to_owned()
        }
        "node:test" | "node:test/reporters" => {
            format!(
                "Unsupported Node.js module \"{specifier}\"; use \"vael:test\" for the VaelJS test runner"
            )
        }
        "node:vm" => {
            "Unsupported Node.js module \"node:vm\"; dynamic VM contexts are excluded by VaelJS"
                .to_owned()
        }
        _ => {
            if specifier
                .strip_prefix("node:")
                .is_some_and(is_known_bare_node_module)
            {
                format!(
                    "Unsupported Node.js built-in module \"{specifier}\"; it is not available in VaelJS"
                )
            } else {
                let suggestion = suggest_closest(specifier, dts_index.node_specifiers(), 3)
                    .map(|best| format!("; did you mean \"{best}\"?"))
                    .unwrap_or_default();
                format!("Unknown Node.js module \"{specifier}\"{suggestion}")
            }
        }
    }
}

fn format_module_hover(mod_doc: &ModuleDoc) -> String {
    let mut out = format!("```ts\nmodule \"{}\"\n```", mod_doc.specifier);
    if let Some(doc) = &mod_doc.doc {
        out.push_str("\n\n");
        out.push_str(doc);
    }
    if let Some(since) = &mod_doc.since {
        out.push_str("\n\n@since ");
        out.push_str(since);
    }
    out
}

fn format_symbol_hover(sym: &ExportedSymbol) -> String {
    let mut out = format!("```ts\n{}\n```", sym.signature);
    if let Some(doc) = &sym.doc {
        out.push_str("\n\n");
        out.push_str(doc);
    }
    if let Some(since) = &sym.since {
        out.push_str("\n\n@since ");
        out.push_str(since);
    }
    out
}

fn format_default_hover(
    mod_doc: &ModuleDoc,
    signature: &str,
    doc: Option<&str>,
    since: Option<&str>,
) -> String {
    let mut out = format!("```ts\n{signature}\n```");
    if let Some(text) = doc.or(mod_doc.doc.as_deref()) {
        out.push_str("\n\n");
        out.push_str(text);
    }
    if let Some(ver) = since.or(mod_doc.since.as_deref()) {
        out.push_str("\n\n@since ");
        out.push_str(ver);
    }
    out
}

#[derive(Debug, Clone)]
enum BindingKind {
    Named(String),
    Default,
    Namespace,
}

#[derive(Debug, Clone)]
struct ImportedBinding {
    module_specifier: String,
    kind: BindingKind,
}

#[derive(Debug, Clone)]
struct ImportedSpecInfo {
    target: BindingKind,
    local_span: (usize, usize),
    local_range: Range,
    imported_span: Option<(usize, usize)>,
    imported_range: Option<Range>,
}

#[derive(Debug, Clone)]
struct ExportedFromSpecInfo {
    orig_name: String,
    orig_range: Range,
}

#[derive(Debug, Clone)]
enum ImportSiteKind {
    Import {
        specifiers: Vec<ImportedSpecInfo>,
    },
    ExportNamed {
        specifiers: Vec<ExportedFromSpecInfo>,
    },
    Other,
}

#[derive(Debug, Clone)]
struct ImportSite {
    specifier: String,
    specifier_span: (usize, usize),
    specifier_range: Range,
    is_type_only: bool,
    kind: ImportSiteKind,
}

struct AnalyzedDocument {
    syntax_diagnostics: Vec<Diagnostic>,
    imports: Vec<ImportSite>,
    bindings: HashMap<String, ImportedBinding>,
}

fn analyze_document(
    uri: &str,
    media_type: MediaType,
    text: &str,
    line_index: &LineIndex,
) -> AnalyzedDocument {
    let (bom_offset, parse_text) = match text.strip_prefix('\u{FEFF}') {
        Some(stripped) => (3usize, stripped),
        None => (0usize, text),
    };

    if let Some((start_rel, end_rel)) = check_syntax_nesting(parse_text, MAX_SYNTAX_NESTING_DEPTH) {
        let start = (start_rel + bom_offset).min(text.len());
        let end = (end_rel + bom_offset).min(text.len());
        return AnalyzedDocument {
            syntax_diagnostics: vec![Diagnostic {
                range: span_to_range(line_index, text, start, end),
                severity: Some(DiagnosticSeverity::Error),
                code: Some("syntax-nesting-limit".to_owned()),
                source: Some(DIAGNOSTIC_SOURCE.to_owned()),
                message: format!(
                    "Syntax nesting depth exceeds maximum of {MAX_SYNTAX_NESTING_DEPTH} levels"
                ),
            }],
            imports: Vec::new(),
            bindings: HashMap::new(),
        };
    }

    let specifier =
        Url::parse(uri).unwrap_or_else(|_| Url::parse("file:///untitled.ts").expect("static url"));

    let parsed = match parse_module(ParseParams {
        specifier: specifier.clone(),
        text: parse_text.into(),
        media_type,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    }) {
        Ok(parsed) => parsed,
        Err(diag) => {
            let syntax_diagnostics = vec![parse_diag_to_lsp(&diag, bom_offset, text, line_index)];
            return AnalyzedDocument {
                syntax_diagnostics,
                imports: Vec::new(),
                bindings: HashMap::new(),
            };
        }
    };

    let mut syntax_diagnostics: Vec<Diagnostic> = parsed
        .diagnostics()
        .iter()
        .map(|d| parse_diag_to_lsp(d, bom_offset, text, line_index))
        .collect();

    if syntax_diagnostics.is_empty()
        && matches!(media_type, MediaType::TypeScript | MediaType::Mts)
        && let Err(reason) = strip_typescript(&specifier, parse_text.to_owned())
    {
        let range = extract_strip_error_range(&specifier, &reason, bom_offset, text, line_index);
        syntax_diagnostics.push(Diagnostic {
            range,
            severity: Some(DiagnosticSeverity::Error),
            code: Some("non-erasable-typescript".to_owned()),
            source: Some(DIAGNOSTIC_SOURCE.to_owned()),
            message: reason,
        });
    }

    let mut imports = Vec::new();
    let mut bindings = HashMap::new();

    for item in parsed.program_ref().body() {
        match item {
            deno_ast::ModuleItemRef::ModuleDecl(ModuleDecl::Import(import_decl)) => {
                let spec_text = import_decl.src.value.to_string_lossy().into_owned();
                let spec_span = spanned_bytes(&import_decl.src, bom_offset, text.len());
                let spec_range = span_to_range(line_index, text, spec_span.0, spec_span.1);
                let mut specs = Vec::new();

                for s in &import_decl.specifiers {
                    match s {
                        ImportSpecifier::Named(named) => {
                            let local_name = named.local.sym.to_string();
                            let local_span = spanned_bytes(&named.local, bom_offset, text.len());
                            let local_range =
                                span_to_range(line_index, text, local_span.0, local_span.1);
                            let (orig_name, imported_span, imported_range) = match &named.imported {
                                Some(imp) => {
                                    let i_span = spanned_bytes(imp, bom_offset, text.len());
                                    let i_range =
                                        span_to_range(line_index, text, i_span.0, i_span.1);
                                    (module_export_name(imp), Some(i_span), Some(i_range))
                                }
                                None => (local_name.clone(), None, None),
                            };
                            let target = BindingKind::Named(orig_name);
                            bindings.insert(
                                local_name,
                                ImportedBinding {
                                    module_specifier: spec_text.clone(),
                                    kind: target.clone(),
                                },
                            );
                            specs.push(ImportedSpecInfo {
                                target,
                                local_span,
                                local_range,
                                imported_span,
                                imported_range,
                            });
                        }
                        ImportSpecifier::Default(def) => {
                            let local_name = def.local.sym.to_string();
                            let local_span = spanned_bytes(&def.local, bom_offset, text.len());
                            let local_range =
                                span_to_range(line_index, text, local_span.0, local_span.1);
                            bindings.insert(
                                local_name,
                                ImportedBinding {
                                    module_specifier: spec_text.clone(),
                                    kind: BindingKind::Default,
                                },
                            );
                            specs.push(ImportedSpecInfo {
                                target: BindingKind::Default,
                                local_span,
                                local_range,
                                imported_span: None,
                                imported_range: None,
                            });
                        }
                        ImportSpecifier::Namespace(ns) => {
                            let local_name = ns.local.sym.to_string();
                            let local_span = spanned_bytes(&ns.local, bom_offset, text.len());
                            let local_range =
                                span_to_range(line_index, text, local_span.0, local_span.1);
                            bindings.insert(
                                local_name,
                                ImportedBinding {
                                    module_specifier: spec_text.clone(),
                                    kind: BindingKind::Namespace,
                                },
                            );
                            specs.push(ImportedSpecInfo {
                                target: BindingKind::Namespace,
                                local_span,
                                local_range,
                                imported_span: None,
                                imported_range: None,
                            });
                        }
                    }
                }

                let all_specs_type_only = !import_decl.specifiers.is_empty()
                    && import_decl
                        .specifiers
                        .iter()
                        .all(ImportSpecifier::is_type_only);
                imports.push(ImportSite {
                    specifier: spec_text,
                    specifier_span: spec_span,
                    specifier_range: spec_range,
                    is_type_only: import_decl.type_only || all_specs_type_only,
                    kind: ImportSiteKind::Import { specifiers: specs },
                });
            }
            deno_ast::ModuleItemRef::ModuleDecl(ModuleDecl::ExportNamed(named)) => {
                if let Some(src) = &named.src {
                    let spec_text = src.value.to_string_lossy().into_owned();
                    let spec_span = spanned_bytes(src.as_ref(), bom_offset, text.len());
                    let spec_range = span_to_range(line_index, text, spec_span.0, spec_span.1);
                    let mut specs = Vec::new();
                    let mut saw_named = false;
                    let mut all_named_type_only = true;
                    for s in &named.specifiers {
                        if let ExportSpecifier::Named(n) = s {
                            saw_named = true;
                            all_named_type_only &= n.is_type_only;
                            let orig_span = spanned_bytes(&n.orig, bom_offset, text.len());
                            let orig_range =
                                span_to_range(line_index, text, orig_span.0, orig_span.1);
                            specs.push(ExportedFromSpecInfo {
                                orig_name: module_export_name(&n.orig),
                                orig_range,
                            });
                        }
                    }
                    imports.push(ImportSite {
                        specifier: spec_text,
                        specifier_span: spec_span,
                        specifier_range: spec_range,
                        is_type_only: named.type_only || (saw_named && all_named_type_only),
                        kind: ImportSiteKind::ExportNamed { specifiers: specs },
                    });
                }
            }
            deno_ast::ModuleItemRef::ModuleDecl(ModuleDecl::ExportAll(export_all)) => {
                let spec_text = export_all.src.value.to_string_lossy().into_owned();
                let spec_span = spanned_bytes(export_all.src.as_ref(), bom_offset, text.len());
                let spec_range = span_to_range(line_index, text, spec_span.0, spec_span.1);
                imports.push(ImportSite {
                    specifier: spec_text,
                    specifier_span: spec_span,
                    specifier_range: spec_range,
                    is_type_only: export_all.type_only,
                    kind: ImportSiteKind::Other,
                });
            }
            deno_ast::ModuleItemRef::ModuleDecl(ModuleDecl::ExportDecl(export_decl)) => {
                collect_dynamic_imports_in_decl(
                    &export_decl.decl,
                    bom_offset,
                    text,
                    line_index,
                    0,
                    &mut imports,
                );
            }
            deno_ast::ModuleItemRef::ModuleDecl(ModuleDecl::ExportDefaultDecl(def_decl)) => {
                match &def_decl.decl {
                    deno_ast::swc::ast::DefaultDecl::Fn(f) => {
                        if let Some(body) = &f.function.body {
                            collect_dynamic_imports_in_stmts(
                                &body.stmts,
                                bom_offset,
                                text,
                                line_index,
                                0,
                                &mut imports,
                            );
                        }
                    }
                    deno_ast::swc::ast::DefaultDecl::Class(c) => {
                        for member in &c.class.body {
                            collect_dynamic_imports_in_class_member(
                                member,
                                bom_offset,
                                text,
                                line_index,
                                0,
                                &mut imports,
                            );
                        }
                    }
                    _ => {}
                }
            }
            deno_ast::ModuleItemRef::ModuleDecl(ModuleDecl::ExportDefaultExpr(def_expr)) => {
                collect_dynamic_imports_in_expr(
                    &def_expr.expr,
                    bom_offset,
                    text,
                    line_index,
                    0,
                    &mut imports,
                );
            }
            deno_ast::ModuleItemRef::ModuleDecl(_) => {}
            deno_ast::ModuleItemRef::Stmt(stmt) => {
                collect_dynamic_imports_in_stmt(
                    stmt,
                    bom_offset,
                    text,
                    line_index,
                    0,
                    &mut imports,
                );
            }
        }
    }

    AnalyzedDocument {
        syntax_diagnostics,
        imports,
        bindings,
    }
}

/// Linear-time pre-parse delimiter nesting scanner protecting `deno_ast` from
/// stack overflow on deeply nested inputs.
fn check_syntax_nesting(text: &str, max_depth: usize) -> Option<(usize, usize)> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Normal,
        LineComment,
        BlockComment,
        String(u8),
        Template,
        Regex,
    }

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut mode = Mode::Normal;
    let mut regex_char_class = false;
    let mut allows_regex = true;
    let mut template_braces: Vec<usize> = Vec::new();

    while i < len {
        let b = bytes[i];
        match mode {
            Mode::LineComment => {
                if b == b'\n' {
                    mode = Mode::Normal;
                }
                i += 1;
            }
            Mode::BlockComment => {
                if b == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    mode = Mode::Normal;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            Mode::String(quote) => {
                if b == b'\\' {
                    i = (i + 2).min(len);
                } else if b == quote {
                    mode = Mode::Normal;
                    allows_regex = false;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            Mode::Regex => {
                if b == b'\\' {
                    i = (i + 2).min(len);
                } else if b == b'[' {
                    regex_char_class = true;
                    i += 1;
                } else if b == b']' && regex_char_class {
                    regex_char_class = false;
                    i += 1;
                } else if b == b'/' && !regex_char_class {
                    mode = Mode::Normal;
                    allows_regex = false;
                    i += 1;
                } else if b == b'\n' {
                    mode = Mode::Normal;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            Mode::Template => {
                if b == b'\\' {
                    i = (i + 2).min(len);
                } else if b == b'`' {
                    mode = Mode::Normal;
                    allows_regex = false;
                    i += 1;
                } else if b == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                    template_braces.push(depth);
                    depth += 1;
                    if depth > max_depth {
                        return Some((i + 1, (i + 2).min(len)));
                    }
                    mode = Mode::Normal;
                    allows_regex = true;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            Mode::Normal => {
                if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
                    mode = Mode::LineComment;
                    i += 2;
                    continue;
                }
                if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    mode = Mode::BlockComment;
                    i += 2;
                    continue;
                }
                if b == b'/' && allows_regex {
                    mode = Mode::Regex;
                    regex_char_class = false;
                    i += 1;
                    continue;
                }
                if b == b'"' || b == b'\'' {
                    mode = Mode::String(b);
                    i += 1;
                    continue;
                }
                if b == b'`' {
                    mode = Mode::Template;
                    i += 1;
                    continue;
                }
                match b {
                    b'(' | b'{' | b'[' => {
                        depth += 1;
                        if depth > max_depth {
                            return Some((i, (i + 1).min(len)));
                        }
                        allows_regex = true;
                        i += 1;
                    }
                    b')' | b']' => {
                        depth = depth.saturating_sub(1);
                        allows_regex = false;
                        i += 1;
                    }
                    b'}' => {
                        depth = depth.saturating_sub(1);
                        if template_braces.last().copied() == Some(depth) {
                            template_braces.pop();
                            mode = Mode::Template;
                        } else {
                            allows_regex = false;
                        }
                        i += 1;
                    }
                    b';' | b',' | b'=' | b':' | b'?' | b'!' | b'&' | b'|' | b'+' | b'-' | b'*'
                    | b'%' | b'<' | b'>' | b'^' | b'~' => {
                        allows_regex = true;
                        i += 1;
                    }
                    b if b.is_ascii_whitespace() => {
                        i += 1;
                    }
                    b if is_ident_byte(b) => {
                        let start = i;
                        i += 1;
                        while i < len && is_ident_byte(bytes[i]) {
                            i += 1;
                        }
                        let word = &text[start..i];
                        allows_regex = matches!(
                            word,
                            "return"
                                | "throw"
                                | "case"
                                | "yield"
                                | "await"
                                | "typeof"
                                | "void"
                                | "delete"
                                | "in"
                                | "of"
                                | "instanceof"
                                | "new"
                                | "else"
                        );
                    }
                    _ => {
                        allows_regex = false;
                        i += 1;
                    }
                }
            }
        }
    }

    None
}

fn extract_strip_error_range(
    specifier: &Url,
    message: &str,
    bom_offset: usize,
    text: &str,
    line_index: &LineIndex,
) -> Range {
    let marker = format!(" at {specifier}:");
    if let Some(pos) = message.rfind(&marker) {
        let rest = &message[pos + marker.len()..];
        let mut parts = rest.split(':');
        if let (Some(line_str), Some(col_str)) = (parts.next(), parts.next())
            && let (Ok(line_1), Ok(col_1)) = (
                line_str.trim().parse::<u32>(),
                col_str
                    .trim_end_matches(|c: char| !c.is_ascii_digit())
                    .parse::<u32>(),
            )
        {
            let line_0 = line_1.saturating_sub(1);
            let col_0 = col_1.saturating_sub(1);
            let extra_bom_col = if line_0 == 0 && bom_offset > 0 { 1 } else { 0 };
            let pos = Position::new(line_0, col_0 + extra_bom_col);
            let clamped =
                line_index.offset_to_position(text, line_index.position_to_offset(text, pos));
            return Range::new(clamped, clamped);
        }
    }
    Range::new(Position::new(0, 0), Position::new(0, 0))
}

fn collect_dynamic_imports_in_stmts(
    stmts: &[Stmt],
    bom_offset: usize,
    text: &str,
    line_index: &LineIndex,
    depth: usize,
    out: &mut Vec<ImportSite>,
) {
    if depth > MAX_AST_DEPTH {
        return;
    }
    for stmt in stmts {
        collect_dynamic_imports_in_stmt(stmt, bom_offset, text, line_index, depth + 1, out);
    }
}

fn collect_dynamic_imports_in_decl(
    decl: &Decl,
    bom_offset: usize,
    text: &str,
    line_index: &LineIndex,
    depth: usize,
    out: &mut Vec<ImportSite>,
) {
    if depth > MAX_AST_DEPTH {
        return;
    }
    match decl {
        Decl::Var(var_decl) => {
            for d in &var_decl.decls {
                if let Some(init) = &d.init {
                    collect_dynamic_imports_in_expr(
                        init,
                        bom_offset,
                        text,
                        line_index,
                        depth + 1,
                        out,
                    );
                }
            }
        }
        Decl::Fn(fn_decl) => {
            if let Some(body) = &fn_decl.function.body {
                collect_dynamic_imports_in_stmts(
                    &body.stmts,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        Decl::Class(class_decl) => {
            for member in &class_decl.class.body {
                collect_dynamic_imports_in_class_member(
                    member,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        _ => {}
    }
}

fn collect_dynamic_imports_in_class_member(
    member: &deno_ast::swc::ast::ClassMember,
    bom_offset: usize,
    text: &str,
    line_index: &LineIndex,
    depth: usize,
    out: &mut Vec<ImportSite>,
) {
    use deno_ast::swc::ast::ClassMember;
    if depth > MAX_AST_DEPTH {
        return;
    }
    match member {
        ClassMember::Constructor(c) => {
            if let Some(body) = &c.body {
                collect_dynamic_imports_in_stmts(
                    &body.stmts,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        ClassMember::Method(m) => {
            if let Some(body) = &m.function.body {
                collect_dynamic_imports_in_stmts(
                    &body.stmts,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        ClassMember::PrivateMethod(m) => {
            if let Some(body) = &m.function.body {
                collect_dynamic_imports_in_stmts(
                    &body.stmts,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        ClassMember::ClassProp(p) => {
            if let Some(val) = &p.value {
                collect_dynamic_imports_in_expr(val, bom_offset, text, line_index, depth + 1, out);
            }
        }
        ClassMember::PrivateProp(p) => {
            if let Some(val) = &p.value {
                collect_dynamic_imports_in_expr(val, bom_offset, text, line_index, depth + 1, out);
            }
        }
        ClassMember::StaticBlock(b) => {
            collect_dynamic_imports_in_stmts(
                &b.body.stmts,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
        }
        _ => {}
    }
}

fn collect_dynamic_imports_in_stmt(
    stmt: &Stmt,
    bom_offset: usize,
    text: &str,
    line_index: &LineIndex,
    depth: usize,
    out: &mut Vec<ImportSite>,
) {
    if depth > MAX_AST_DEPTH {
        return;
    }
    match stmt {
        Stmt::Block(block) => {
            collect_dynamic_imports_in_stmts(
                &block.stmts,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
        }
        Stmt::Expr(expr_stmt) => {
            collect_dynamic_imports_in_expr(
                &expr_stmt.expr,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
        }
        Stmt::Return(ret) => {
            if let Some(arg) = &ret.arg {
                collect_dynamic_imports_in_expr(arg, bom_offset, text, line_index, depth + 1, out);
            }
        }
        Stmt::Throw(throw) => {
            collect_dynamic_imports_in_expr(
                &throw.arg,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
        }
        Stmt::If(if_stmt) => {
            collect_dynamic_imports_in_expr(
                &if_stmt.test,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
            collect_dynamic_imports_in_stmt(
                &if_stmt.cons,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
            if let Some(alt) = &if_stmt.alt {
                collect_dynamic_imports_in_stmt(alt, bom_offset, text, line_index, depth + 1, out);
            }
        }
        Stmt::While(w) => {
            collect_dynamic_imports_in_expr(&w.test, bom_offset, text, line_index, depth + 1, out);
            collect_dynamic_imports_in_stmt(&w.body, bom_offset, text, line_index, depth + 1, out);
        }
        Stmt::DoWhile(dw) => {
            collect_dynamic_imports_in_stmt(&dw.body, bom_offset, text, line_index, depth + 1, out);
            collect_dynamic_imports_in_expr(&dw.test, bom_offset, text, line_index, depth + 1, out);
        }
        Stmt::For(f) => {
            if let Some(VarDeclOrExpr::VarDecl(v)) = &f.init {
                for d in &v.decls {
                    if let Some(init) = &d.init {
                        collect_dynamic_imports_in_expr(
                            init,
                            bom_offset,
                            text,
                            line_index,
                            depth + 1,
                            out,
                        );
                    }
                }
            } else if let Some(VarDeclOrExpr::Expr(e)) = &f.init {
                collect_dynamic_imports_in_expr(e, bom_offset, text, line_index, depth + 1, out);
            }
            if let Some(t) = &f.test {
                collect_dynamic_imports_in_expr(t, bom_offset, text, line_index, depth + 1, out);
            }
            if let Some(u) = &f.update {
                collect_dynamic_imports_in_expr(u, bom_offset, text, line_index, depth + 1, out);
            }
            collect_dynamic_imports_in_stmt(&f.body, bom_offset, text, line_index, depth + 1, out);
        }
        Stmt::ForIn(fi) => {
            collect_dynamic_imports_in_expr(
                &fi.right,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
            collect_dynamic_imports_in_stmt(&fi.body, bom_offset, text, line_index, depth + 1, out);
        }
        Stmt::ForOf(fo) => {
            collect_dynamic_imports_in_expr(
                &fo.right,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
            collect_dynamic_imports_in_stmt(&fo.body, bom_offset, text, line_index, depth + 1, out);
        }
        Stmt::Try(t) => {
            collect_dynamic_imports_in_stmts(
                &t.block.stmts,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
            if let Some(handler) = &t.handler {
                collect_dynamic_imports_in_stmts(
                    &handler.body.stmts,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
            if let Some(fin) = &t.finalizer {
                collect_dynamic_imports_in_stmts(
                    &fin.stmts,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        Stmt::Switch(sw) => {
            collect_dynamic_imports_in_expr(
                &sw.discriminant,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
            for case in &sw.cases {
                if let Some(test) = &case.test {
                    collect_dynamic_imports_in_expr(
                        test,
                        bom_offset,
                        text,
                        line_index,
                        depth + 1,
                        out,
                    );
                }
                collect_dynamic_imports_in_stmts(
                    &case.cons,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        Stmt::Labeled(l) => {
            collect_dynamic_imports_in_stmt(&l.body, bom_offset, text, line_index, depth + 1, out);
        }
        Stmt::Decl(decl) => {
            collect_dynamic_imports_in_decl(decl, bom_offset, text, line_index, depth + 1, out);
        }
        _ => {}
    }
}

fn collect_dynamic_imports_in_expr(
    expr: &Expr,
    bom_offset: usize,
    text: &str,
    line_index: &LineIndex,
    depth: usize,
    out: &mut Vec<ImportSite>,
) {
    if depth > MAX_AST_DEPTH {
        return;
    }
    match expr {
        Expr::Call(call) => {
            if matches!(call.callee, Callee::Import(_))
                && let Some(first) = call.args.first()
                && first.spread.is_none()
                && let Expr::Lit(Lit::Str(str_lit)) = &*first.expr
            {
                let spec_text = str_lit.value.to_string_lossy().into_owned();
                let spec_span = spanned_bytes(str_lit, bom_offset, text.len());
                let spec_range = span_to_range(line_index, text, spec_span.0, spec_span.1);
                out.push(ImportSite {
                    specifier: spec_text,
                    specifier_span: spec_span,
                    specifier_range: spec_range,
                    is_type_only: false,
                    kind: ImportSiteKind::Other,
                });
            }
            if let Callee::Expr(callee_expr) = &call.callee {
                collect_dynamic_imports_in_expr(
                    callee_expr,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
            for arg in &call.args {
                collect_dynamic_imports_in_expr(
                    &arg.expr,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        Expr::Await(a) => {
            collect_dynamic_imports_in_expr(&a.arg, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::Paren(p) => {
            collect_dynamic_imports_in_expr(&p.expr, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::Unary(u) => {
            collect_dynamic_imports_in_expr(&u.arg, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::Bin(b) => {
            collect_dynamic_imports_in_expr(&b.left, bom_offset, text, line_index, depth + 1, out);
            collect_dynamic_imports_in_expr(&b.right, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::Assign(a) => {
            collect_dynamic_imports_in_expr(&a.right, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::Cond(c) => {
            collect_dynamic_imports_in_expr(&c.test, bom_offset, text, line_index, depth + 1, out);
            collect_dynamic_imports_in_expr(&c.cons, bom_offset, text, line_index, depth + 1, out);
            collect_dynamic_imports_in_expr(&c.alt, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::Seq(s) => {
            for e in &s.exprs {
                collect_dynamic_imports_in_expr(e, bom_offset, text, line_index, depth + 1, out);
            }
        }
        Expr::Array(a) => {
            for elem in a.elems.iter().flatten() {
                collect_dynamic_imports_in_expr(
                    &elem.expr,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        Expr::Object(o) => {
            for prop in &o.props {
                if let deno_ast::swc::ast::PropOrSpread::Prop(p) = prop {
                    match &**p {
                        deno_ast::swc::ast::Prop::KeyValue(kv) => {
                            collect_dynamic_imports_in_expr(
                                &kv.value,
                                bom_offset,
                                text,
                                line_index,
                                depth + 1,
                                out,
                            );
                        }
                        deno_ast::swc::ast::Prop::Method(m) => {
                            if let Some(body) = &m.function.body {
                                collect_dynamic_imports_in_stmts(
                                    &body.stmts,
                                    bom_offset,
                                    text,
                                    line_index,
                                    depth + 1,
                                    out,
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Expr::Member(m) => {
            collect_dynamic_imports_in_expr(&m.obj, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::OptChain(o) => {
            if let deno_ast::swc::ast::OptChainBase::Member(m) = &*o.base {
                collect_dynamic_imports_in_expr(
                    &m.obj,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            } else if let deno_ast::swc::ast::OptChainBase::Call(c) = &*o.base {
                collect_dynamic_imports_in_expr(
                    &c.callee,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
                for arg in &c.args {
                    collect_dynamic_imports_in_expr(
                        &arg.expr,
                        bom_offset,
                        text,
                        line_index,
                        depth + 1,
                        out,
                    );
                }
            }
        }
        Expr::Arrow(a) => match &*a.body {
            BlockStmtOrExpr::BlockStmt(b) => {
                collect_dynamic_imports_in_stmts(
                    &b.stmts,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
            BlockStmtOrExpr::Expr(e) => {
                collect_dynamic_imports_in_expr(e, bom_offset, text, line_index, depth + 1, out);
            }
        },
        Expr::Fn(f) => {
            if let Some(body) = &f.function.body {
                collect_dynamic_imports_in_stmts(
                    &body.stmts,
                    bom_offset,
                    text,
                    line_index,
                    depth + 1,
                    out,
                );
            }
        }
        Expr::New(n) => {
            collect_dynamic_imports_in_expr(
                &n.callee,
                bom_offset,
                text,
                line_index,
                depth + 1,
                out,
            );
            if let Some(args) = &n.args {
                for arg in args {
                    collect_dynamic_imports_in_expr(
                        &arg.expr,
                        bom_offset,
                        text,
                        line_index,
                        depth + 1,
                        out,
                    );
                }
            }
        }
        Expr::TsAs(t) => {
            collect_dynamic_imports_in_expr(&t.expr, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::TsSatisfies(t) => {
            collect_dynamic_imports_in_expr(&t.expr, bom_offset, text, line_index, depth + 1, out);
        }
        Expr::TsNonNull(t) => {
            collect_dynamic_imports_in_expr(&t.expr, bom_offset, text, line_index, depth + 1, out);
        }
        _ => {}
    }
}

fn parse_diag_to_lsp(
    diag: &deno_ast::ParseDiagnostic,
    bom_offset: usize,
    text: &str,
    line_index: &LineIndex,
) -> Diagnostic {
    let range = diag.range();
    let start =
        (range.start.as_byte_index(StartSourcePos::START_SOURCE_POS) + bom_offset).min(text.len());
    let mut end =
        (range.end.as_byte_index(StartSourcePos::START_SOURCE_POS) + bom_offset).min(text.len());
    if end < start {
        end = start;
    }
    Diagnostic {
        range: span_to_range(line_index, text, start, end),
        severity: Some(DiagnosticSeverity::Error),
        code: Some(diag.code().into_owned()),
        source: Some(DIAGNOSTIC_SOURCE.to_owned()),
        message: diag.message().into_owned(),
    }
}

fn spanned_bytes<T: SourceRangedForSpanned>(
    node: &T,
    bom_offset: usize,
    text_len: usize,
) -> (usize, usize) {
    let start =
        (node.start().as_byte_index(StartSourcePos::START_SOURCE_POS) + bom_offset).min(text_len);
    let end = (node.end().as_byte_index(StartSourcePos::START_SOURCE_POS) + bom_offset)
        .min(text_len)
        .max(start);
    (start, end)
}

fn span_to_range(line_index: &LineIndex, text: &str, start: usize, end: usize) -> Range {
    Range::new(
        line_index.offset_to_position(text, start),
        line_index.offset_to_position(text, end),
    )
}

fn module_export_name(name: &ModuleExportName) -> String {
    match name {
        ModuleExportName::Ident(ident) => ident.sym.to_string(),
        ModuleExportName::Str(s) => s.value.to_string_lossy().into_owned(),
    }
}

fn detect_media_type(uri: &str, language_id: &str) -> Option<MediaType> {
    let path_part = Url::parse(uri)
        .ok()
        .map(|u| u.path().to_owned())
        .unwrap_or_else(|| uri.to_owned());
    let lower_path = path_part.to_ascii_lowercase();
    if lower_path.ends_with(".d.ts")
        || lower_path.ends_with(".d.mts")
        || lower_path.ends_with(".d.cts")
    {
        return None;
    }
    match Path::new(&path_part)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("ts") => Some(MediaType::TypeScript),
        Some("mts") => Some(MediaType::Mts),
        Some("cts") => Some(MediaType::Cts),
        Some("js") => Some(MediaType::JavaScript),
        Some("mjs") => Some(MediaType::Mjs),
        Some("cjs") => Some(MediaType::Cjs),
        Some("tsx") => Some(MediaType::Tsx),
        Some("jsx") => Some(MediaType::Jsx),
        Some(_) => None,
        None => match language_id {
            "typescript" | "typescriptreact" => Some(MediaType::TypeScript),
            "javascript" | "javascriptreact" => Some(MediaType::JavaScript),
            _ => None,
        },
    }
}

fn is_vael_manifest_uri(uri: &str) -> bool {
    let path_part = Url::parse(uri)
        .ok()
        .map(|u| u.path().to_owned())
        .unwrap_or_else(|| uri.to_owned());
    Path::new(&path_part)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name == vaeljs_manifest::MANIFEST_FILE_NAME)
}

fn validate_manifest_document(text: &str) -> Vec<Diagnostic> {
    match Manifest::parse(text) {
        Ok(_) => Vec::new(),
        Err(err) => vec![Diagnostic {
            range: Range::new(Position::new(0, 0), Position::new(0, 0)),
            severity: Some(DiagnosticSeverity::Error),
            code: Some("invalid-vael-manifest".to_owned()),
            source: Some(DIAGNOSTIC_SOURCE.to_owned()),
            message: err.to_string(),
        }],
    }
}

fn resolve_identifier_at_offset(
    text: &str,
    offset: usize,
    bindings: &HashMap<String, ImportedBinding>,
) -> Option<(ImportedBinding, (usize, usize))> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut probe = offset.min(bytes.len());
    if probe == bytes.len() || !is_ident_byte(bytes[probe]) {
        if probe > 0 && is_ident_byte(bytes[probe - 1]) {
            probe -= 1;
        } else {
            return None;
        }
    }

    let mut start = probe;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = probe + 1;
    while end < bytes.len() && is_ident_byte(bytes[end]) {
        end += 1;
    }
    let ident = text.get(start..end)?;

    // Check if this identifier is preceded by `.` (e.g. `ns.symbol`).
    let before = text[..start].trim_end();
    if let Some(before_dot) = before.strip_suffix('.') {
        let before_dot = before_dot.trim_end();
        let mut ns_start = before_dot.len();
        let b = before_dot.as_bytes();
        while ns_start > 0 && is_ident_byte(b[ns_start - 1]) {
            ns_start -= 1;
        }
        let ns_name = &before_dot[ns_start..];
        if let Some(binding) = bindings.get(ns_name)
            && matches!(binding.kind, BindingKind::Namespace)
        {
            return Some((
                ImportedBinding {
                    module_specifier: binding.module_specifier.clone(),
                    kind: BindingKind::Named(ident.to_owned()),
                },
                (start, end),
            ));
        }
        return None;
    }

    bindings.get(ident).cloned().map(|b| (b, (start, end)))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn detect_module_specifier_completion(text: &str, offset: usize) -> Option<String> {
    let offset = offset.min(text.len());
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = &before[line_start..];

    let mut in_quote: Option<(u8, usize)> = None;
    let mut escaped = false;
    for (idx, b) in line.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quote.is_some() && b == b'\\' {
            escaped = true;
            continue;
        }
        if let Some((q, _)) = in_quote {
            if b == q {
                in_quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            in_quote = Some((b, idx));
        }
    }

    let (_quote, quote_idx) = in_quote?;
    let prefix = line[quote_idx + 1..].to_owned();
    let before_quote = line[..quote_idx].trim_end();

    if before_quote.ends_with("from")
        || before_quote.ends_with("import")
        || before_quote.ends_with("import(")
    {
        return Some(prefix);
    }

    if let Some(stripped) = before_quote.strip_suffix("from")
        && (stripped.is_empty() || !stripped.ends_with(is_ident_char))
    {
        return Some(prefix);
    }

    None
}

fn is_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'
}

fn detect_named_import_completion(text: &str, offset: usize) -> Option<(String, String)> {
    let offset = offset.min(text.len());
    let window_start = floor_char_boundary(text, offset.saturating_sub(2048));
    let before = &text[window_start..offset];

    let lbrace_rel = before.rfind('{')?;
    let after_lbrace = &before[lbrace_rel + 1..];
    if after_lbrace.contains('}') || after_lbrace.contains(';') {
        return None;
    }

    let head = before[..lbrace_rel].trim_end();
    let stmt_start = head.rfind([';', '\n']).map_or(0, |idx| idx + 1);
    let stmt_head = head[stmt_start..].trim_start();
    if !(stmt_head.starts_with("import") || stmt_head.starts_with("export")) {
        return None;
    }

    let mut prefix_start = after_lbrace.len();
    for (idx, ch) in after_lbrace.char_indices().rev() {
        if is_ident_char(ch) {
            prefix_start = idx;
        } else {
            break;
        }
    }
    let prefix = after_lbrace[prefix_start..].to_owned();

    let window_end = ceil_char_boundary(text, (offset + 2048).min(text.len()));
    let after = &text[offset..window_end];
    let rbrace_rel = after.find('}')?;
    let after_brace = after[rbrace_rel + 1..].trim_start();
    let after_from = after_brace.strip_prefix("from")?.trim_start();
    let mut chars = after_from.chars();
    let quote = chars.next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = chars.as_str();
    let end_quote = rest.find(quote)?;
    let specifier = rest[..end_quote].to_owned();

    Some((specifier, prefix))
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

#[derive(Clone, Debug, Default)]
struct ManifestContext {
    resolver: Option<ImportResolver>,
    import_keys: Vec<(String, String)>,
    workspace_packages: Vec<String>,
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn load_explicit_manifest(path: &Path) -> Option<ManifestContext> {
    let manifest = Manifest::from_path(path).ok()?;
    let canonical = std::fs::canonicalize(path).ok()?;
    if !manifest.workspaces.is_empty() {
        let workspace = Workspace::load(&canonical).ok()?;
        let resolver = ImportResolver::from_workspace(&workspace, None).ok()?;
        return Some(build_manifest_context(
            resolver,
            Some(&workspace),
            &workspace.root_manifest().imports,
            None,
        ));
    }
    let dir = canonical.parent()?.to_path_buf();
    let discovered = DiscoveredManifest {
        path: canonical,
        dir,
        manifest,
    };
    let resolver = ImportResolver::from_manifest(&discovered);
    Some(build_manifest_context(
        resolver,
        None,
        &discovered.manifest.imports,
        None,
    ))
}

fn resolve_manifest_scope(
    doc_path: Option<&Path>,
    workspace_roots: &[PathBuf],
) -> Option<(PathBuf, PathBuf)> {
    if let Some(path) = doc_path
        && let Some(dir) = path.parent()
        && let Ok(canon_dir) = std::fs::canonicalize(dir)
    {
        if workspace_roots.is_empty() {
            return Some((canon_dir.clone(), canon_dir));
        }
        if let Some(ws_root) = workspace_roots
            .iter()
            .filter(|root| canon_dir.starts_with(root))
            .max_by_key(|root| root.as_os_str().len())
        {
            return Some((canon_dir, ws_root.clone()));
        }
        return None;
    }

    if doc_path.is_none()
        && let Some(ws_root) = workspace_roots.first()
        && ws_root.is_dir()
    {
        return Some((ws_root.clone(), ws_root.clone()));
    }

    None
}

fn try_load_manifest_in_scope(
    doc_path: Option<&Path>,
    scope_dir: &Path,
    stop_dir: &Path,
) -> (Option<PathBuf>, ManifestContext) {
    let Ok(Some(discovered)) = discover_manifest(scope_dir, Some(stop_dir)) else {
        return (None, ManifestContext::default());
    };
    let manifest_path = discovered.path.clone();

    if !discovered.manifest.workspaces.is_empty() {
        let Ok(workspace) = Workspace::load(&discovered.path) else {
            return (Some(manifest_path), ManifestContext::default());
        };
        let active = doc_path
            .filter(|p| std::fs::symlink_metadata(p).is_ok())
            .and_then(|p| workspace.member_for_path(p).ok().flatten());
        let Ok(resolver) = ImportResolver::from_workspace(&workspace, active.map(|m| m.name()))
        else {
            return (Some(manifest_path), ManifestContext::default());
        };
        return (
            Some(manifest_path),
            build_manifest_context(
                resolver,
                Some(&workspace),
                &discovered.manifest.imports,
                active.map(|m| &m.manifest.imports),
            ),
        );
    }

    // Check upward for a parent workspace manifest, strictly bounded by `stop_dir`.
    if discovered.dir != stop_dir {
        let mut probe = discovered.dir.parent().map(Path::to_path_buf);
        for _ in 0..MAX_DISCOVERY_DEPTH {
            let Some(parent_dir) = probe else {
                break;
            };
            if !parent_dir.starts_with(stop_dir) {
                break;
            }
            let Ok(Some(parent_discovered)) = discover_manifest(&parent_dir, Some(stop_dir)) else {
                break;
            };
            if !parent_discovered.manifest.workspaces.is_empty() {
                if let Ok(workspace) = Workspace::load(&parent_discovered.path)
                    && let Some(member) = workspace
                        .members()
                        .find(|m| m.manifest_path == discovered.path)
                    && let Ok(resolver) =
                        ImportResolver::from_workspace(&workspace, Some(member.name()))
                {
                    return (
                        Some(parent_discovered.path),
                        build_manifest_context(
                            resolver,
                            Some(&workspace),
                            &workspace.root_manifest().imports,
                            Some(&member.manifest.imports),
                        ),
                    );
                }
                break;
            }
            if parent_discovered.dir == stop_dir {
                break;
            }
            probe = parent_discovered.dir.parent().map(Path::to_path_buf);
        }
    }

    let resolver = ImportResolver::from_manifest(&discovered);
    let ctx = build_manifest_context(resolver, None, &discovered.manifest.imports, None);
    (Some(manifest_path), ctx)
}

fn build_manifest_context(
    resolver: ImportResolver,
    workspace: Option<&Workspace>,
    root_imports: &vaeljs_manifest::ImportMap,
    active_imports: Option<&vaeljs_manifest::ImportMap>,
) -> ManifestContext {
    let mut key_map: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in root_imports.iter() {
        key_map.insert(k.to_owned(), v.canonical().to_owned());
    }
    if let Some(active) = active_imports {
        for (k, v) in active.iter() {
            key_map.insert(k.to_owned(), v.canonical().to_owned());
        }
    }
    let import_keys = key_map.into_iter().collect();

    let mut workspace_packages = Vec::new();
    if let Some(ws) = workspace {
        for member in ws.members() {
            let pkg_name = member.name().as_str();
            match &member.manifest.exports {
                Some(Exports::Single(_)) => {
                    workspace_packages.push(pkg_name.to_owned());
                }
                Some(Exports::Map(map)) => {
                    for export_key in map.keys() {
                        let key_str = export_key.as_str();
                        if key_str == "." {
                            workspace_packages.push(pkg_name.to_owned());
                        } else if let Some(sub) = key_str.strip_prefix("./") {
                            workspace_packages.push(format!("{pkg_name}/{sub}"));
                        }
                    }
                }
                None => {}
            }
        }
    }

    ManifestContext {
        resolver: Some(resolver),
        import_keys,
        workspace_packages,
    }
}

fn allowed_workspace_roots(doc_path: Option<&Path>, workspace_roots: &[PathBuf]) -> Vec<PathBuf> {
    if !workspace_roots.is_empty() {
        if let Some(path) = doc_path
            && let Some(dir) = path.parent()
            && let Ok(canon_dir) = std::fs::canonicalize(dir)
            && !workspace_roots.iter().any(|r| canon_dir.starts_with(r))
        {
            return Vec::new();
        }
        return workspace_roots.to_vec();
    }

    doc_path
        .and_then(Path::parent)
        .and_then(|dir| std::fs::canonicalize(dir).ok())
        .into_iter()
        .collect()
}

enum Containment {
    Inside(PathBuf),
    MissingInside,
    Escapes,
}

fn canonicalize_contained(candidate: &Path, allowed_roots: &[PathBuf]) -> Containment {
    if allowed_roots.is_empty() {
        return Containment::Escapes;
    }

    if let Ok(canon) = std::fs::canonicalize(candidate) {
        return if allowed_roots.iter().any(|root| canon.starts_with(root)) {
            Containment::Inside(canon)
        } else {
            Containment::Escapes
        };
    }

    // For non-existent files or dangling symlinks, check symlink target if symlink,
    // otherwise resolve longest existing ancestor and verify containment.
    if std::fs::symlink_metadata(candidate)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        if let Ok(link_target) = std::fs::read_link(candidate) {
            let resolved_link = if link_target.is_absolute() {
                link_target
            } else if let Some(parent) = candidate.parent() {
                parent.join(link_target)
            } else {
                link_target
            };
            let normalized = lexical_normalize(&resolved_link);
            if !allowed_roots
                .iter()
                .any(|root| normalized.starts_with(root))
            {
                return Containment::Escapes;
            }
        }
        return Containment::MissingInside;
    }

    let normalized = lexical_normalize(candidate);
    let mut probe = normalized.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(canon_ancestor) = std::fs::canonicalize(probe) {
            let mut full = canon_ancestor;
            for seg in tail.iter().rev() {
                full.push(seg);
            }
            return if allowed_roots.iter().any(|root| full.starts_with(root)) {
                Containment::MissingInside
            } else {
                Containment::Escapes
            };
        }
        let Some(name) = probe.file_name() else {
            return Containment::Escapes;
        };
        tail.push(name.to_os_string());
        let Some(parent) = probe.parent() else {
            return Containment::Escapes;
        };
        probe = parent;
    }
}

fn find_materialized_dts(
    doc_path: Option<&Path>,
    allowed_roots: &[PathBuf],
    workspace_roots: &[PathBuf],
    dts_rel_path: &str,
) -> Option<PathBuf> {
    if allowed_roots.is_empty() {
        return None;
    }

    if let Some(path) = doc_path
        && let Some(dir) = path.parent()
        && let Ok(canon_dir) = std::fs::canonicalize(dir)
    {
        let mut current: Option<&Path> = Some(&canon_dir);
        for _ in 0..=MAX_DISCOVERY_DEPTH {
            let Some(dir_path) = current else {
                break;
            };
            if !allowed_roots.iter().any(|r| dir_path.starts_with(r)) {
                break;
            }
            for base in [".vael/types", "types"] {
                let candidate = dir_path.join(base).join(dts_rel_path);
                if let Containment::Inside(canon_file) =
                    canonicalize_contained(&candidate, allowed_roots)
                    && canon_file.is_file()
                {
                    return Some(canon_file);
                }
            }
            if allowed_roots.iter().any(|r| r == dir_path) {
                break;
            }
            current = dir_path.parent();
        }
    }

    for root in workspace_roots {
        for base in [".vael/types", "types"] {
            let candidate = root.join(base).join(dts_rel_path);
            if let Containment::Inside(canon_file) =
                canonicalize_contained(&candidate, allowed_roots)
                && canon_file.is_file()
            {
                return Some(canon_file);
            }
        }
    }

    None
}

pub(crate) fn uri_to_file_path(uri: &str) -> Option<PathBuf> {
    let url = Url::parse(uri).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    url.to_file_path().ok()
}

fn strip_query_and_fragment(spec: &str) -> &str {
    let end = spec.find(['?', '#']).unwrap_or(spec.len());
    &spec[..end]
}

fn is_declaration_ext(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".d.ts") || lower.ends_with(".d.mts") || lower.ends_with(".d.cts")
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn suggest_closest<'a>(
    needle: &str,
    candidates: impl Iterator<Item = &'a str>,
    max_dist: usize,
) -> Option<&'a str> {
    if needle.len() > MAX_EDIT_DISTANCE_INPUT_BYTES {
        return None;
    }
    let mut best: Option<(&'a str, usize)> = None;
    for candidate in candidates {
        let dist = edit_distance(needle, candidate, max_dist);
        if dist <= max_dist && best.is_none_or(|(_, b_dist)| dist < b_dist) {
            best = Some((candidate, dist));
        }
    }
    best.map(|(c, _)| c)
}

fn edit_distance(a: &str, b: &str, max_dist: usize) -> usize {
    if a.len() > MAX_EDIT_DISTANCE_INPUT_BYTES || b.len() > MAX_EDIT_DISTANCE_INPUT_BYTES {
        return max_dist + 1;
    }
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.len().abs_diff(b_chars.len()) > max_dist {
        return max_dist + 1;
    }

    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];

    for ca in a_chars {
        curr[0] = prev[0] + 1;
        let mut row_min = curr[0];
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
            row_min = row_min.min(curr[j + 1]);
        }
        if row_min > max_dist {
            return max_dist + 1;
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    prev[b_chars.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance_short_circuits_on_oversized_inputs() {
        let huge = format!("vael:{}", "a".repeat(500_000));
        assert_eq!(edit_distance(&huge, "vael:fs", 3), 4);
        assert_eq!(edit_distance("vael:fs", &huge, 3), 4);
        assert_eq!(edit_distance("vael:fso", "vael:fs", 3), 1);
    }

    #[test]
    fn syntax_nesting_guard_ignores_strings_comments_and_catches_deep_nesting() {
        let in_string = format!("const s = \"{}\";", "(".repeat(500));
        assert!(check_syntax_nesting(&in_string, MAX_SYNTAX_NESTING_DEPTH).is_none());

        let in_comment = format!("// {}\nconst ok = 1;", "{".repeat(500));
        assert!(check_syntax_nesting(&in_comment, MAX_SYNTAX_NESTING_DEPTH).is_none());

        let deep_parens = format!("{}1", "(".repeat(500));
        assert!(check_syntax_nesting(&deep_parens, MAX_SYNTAX_NESTING_DEPTH).is_some());

        let deep_braces = format!("{}1;{}", "{".repeat(3000), "}".repeat(3000));
        assert!(check_syntax_nesting(&deep_braces, MAX_SYNTAX_NESTING_DEPTH).is_some());
    }
}
