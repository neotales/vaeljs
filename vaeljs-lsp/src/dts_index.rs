//! Embedded TypeScript declaration index built from `vaeljs-dts`.
//!
//! Parses all V8 profile `.d.ts` files (`88` `vael:*` and `54` `node:*`
//! modules) using `deno_ast` so hover, completions, diagnostics, and
//! go-to-definition resolve 1:1 against the runtime declaration bundles.

use std::collections::BTreeMap;

use deno_ast::swc::ast::{
    Decl, ExportDecl, ExportSpecifier, ModuleDecl, ModuleExportName, ModuleItem, Pat, Stmt,
    TsModuleDecl, TsModuleName, TsNamespaceBody,
};
use deno_ast::swc::common::comments::CommentKind;
use deno_ast::{MediaType, ParseParams, SourceRangedForSpanned, StartSourcePos, parse_module};
use url::Url;
use vaeljs_dts::Profile;

use crate::protocol::LineIndex;

/// Kind of an exported symbol declared inside a `.d.ts` module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    /// Function declaration (`export function ...`).
    Function,
    /// Class declaration (`export class ...`).
    Class,
    /// Value constant (`export const ...`, `export let ...`, `export var ...`).
    Constant,
    /// TypeScript interface (`export interface ...`).
    Interface,
    /// TypeScript type alias or enum (`export type ...`, `export enum ...`).
    Type,
}

/// Metadata for a single exported symbol in a built-in `.d.ts` module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedSymbol {
    /// Exported symbol name.
    pub name: String,
    /// Symbol declaration kind.
    pub kind: SymbolKind,
    /// Whether this symbol is type-only (`interface` or `type`).
    pub is_type_only: bool,
    /// TypeScript signature snippet for hover and completion details.
    pub signature: String,
    /// Cleaned JSDoc summary/body text without the `@since` tag line.
    pub doc: Option<String>,
    /// Version extracted from `@since <version>`.
    pub since: Option<String>,
    /// Relative path inside `.vael/types/` (for example `"vael/fs.d.ts"`).
    pub dts_path: String,
    /// Zero-based line number of the declaration inside `dts_path`.
    pub line: u32,
    /// Zero-based UTF-16 character offset on `line`.
    pub character: u32,
}

/// Metadata for a module's `export default` declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultExportDoc {
    /// TypeScript signature snippet for the default export.
    pub signature: String,
    /// Cleaned JSDoc summary/body text.
    pub doc: Option<String>,
    /// Version extracted from `@since <version>`.
    pub since: Option<String>,
    /// Relative path inside `.vael/types/`.
    pub dts_path: String,
    /// Zero-based line number of the default export inside `dts_path`.
    pub line: u32,
    /// Zero-based UTF-16 character offset on `line`.
    pub character: u32,
}

/// Indexed metadata for a single `vael:*` or `node:*` built-in module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleDoc {
    /// Canonical module specifier (for example `"vael:fs"` or `"node:fs"`).
    pub specifier: String,
    /// Relative path inside `.vael/types/`.
    pub dts_path: String,
    /// Zero-based line number of `declare module "<specifier>"`.
    pub line: u32,
    /// Zero-based UTF-16 character offset of `declare module "<specifier>"`.
    pub character: u32,
    /// Module JSDoc summary/body text.
    pub doc: Option<String>,
    /// Version extracted from `@since <version>` on the module JSDoc.
    pub since: Option<String>,
    /// Whether the module exposes a default export.
    pub has_default: bool,
    /// Details about the default export when present.
    pub default_export: Option<DefaultExportDoc>,
    /// Named exports indexed by exported symbol name.
    pub symbols: BTreeMap<String, ExportedSymbol>,
}

/// Complete index of all `vael:*` and `node:*` modules in [`Profile::V8`].
#[derive(Debug, Clone)]
pub struct DtsIndex {
    modules: BTreeMap<String, ModuleDoc>,
}

impl Default for DtsIndex {
    fn default() -> Self {
        Self::build_v8()
    }
}

impl DtsIndex {
    /// Builds the declaration index from all embedded `.d.ts` files for `profile`.
    #[must_use]
    pub fn build(profile: Profile) -> Self {
        let mut modules = BTreeMap::new();
        for file in profile.files() {
            if file.specifier.is_none() {
                continue;
            }
            for doc in parse_dts_file(file.path, file.content) {
                modules.insert(doc.specifier.clone(), doc);
            }
        }
        Self { modules }
    }

    /// Builds the declaration index from all embedded [`Profile::V8`] `.d.ts` files.
    #[must_use]
    pub fn build_v8() -> Self {
        Self::build(Profile::V8)
    }

    /// Looks up metadata for a canonical `vael:*` or `node:*` specifier.
    #[must_use]
    pub fn module(&self, specifier: &str) -> Option<&ModuleDoc> {
        self.modules.get(specifier)
    }

    /// Returns all indexed modules keyed by canonical specifier.
    #[must_use]
    pub fn modules(&self) -> &BTreeMap<String, ModuleDoc> {
        &self.modules
    }

    /// Iterates over all canonical `vael:*` module specifiers in sorted order.
    pub fn vael_specifiers(&self) -> impl Iterator<Item = &str> {
        self.modules
            .keys()
            .map(String::as_str)
            .filter(|spec| spec.starts_with("vael:"))
    }

    /// Iterates over all canonical `node:*` module specifiers in sorted order.
    pub fn node_specifiers(&self) -> impl Iterator<Item = &str> {
        self.modules
            .keys()
            .map(String::as_str)
            .filter(|spec| spec.starts_with("node:"))
    }
}

fn parse_dts_file(dts_path: &str, content: &str) -> Vec<ModuleDoc> {
    let url = Url::parse(&format!("file:///vael-types/{dts_path}"))
        .unwrap_or_else(|_| Url::parse("file:///vael-types/index.d.ts").expect("static url"));
    let Ok(parsed) = parse_module(ParseParams {
        specifier: url,
        text: content.into(),
        media_type: MediaType::Dts,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    }) else {
        return Vec::new();
    };

    let line_index = LineIndex::new(content);
    let mut out = Vec::new();
    let program = parsed.program_ref();

    for item in program.body() {
        let deno_ast::ModuleItemRef::Stmt(Stmt::Decl(Decl::TsModule(ts_mod))) = item else {
            continue;
        };
        if let Some(doc) = extract_module_doc(&parsed, content, &line_index, dts_path, ts_mod) {
            out.push(doc);
        }
    }

    out
}

fn extract_module_doc(
    parsed: &deno_ast::ParsedSource,
    content: &str,
    line_index: &LineIndex,
    dts_path: &str,
    ts_mod: &TsModuleDecl,
) -> Option<ModuleDoc> {
    let TsModuleName::Str(spec_str) = &ts_mod.id else {
        return None;
    };
    let specifier = spec_str.value.to_string_lossy().into_owned();
    let mod_start = ts_mod
        .start()
        .as_byte_index(StartSourcePos::START_SOURCE_POS);
    let mod_pos = line_index.offset_to_position(content, mod_start);
    let (doc, since) = leading_jsdoc(parsed, ts_mod.start());

    let mut symbols: BTreeMap<String, ExportedSymbol> = BTreeMap::new();
    let mut has_default = false;
    let mut default_export: Option<DefaultExportDoc> = None;

    if let Some(TsNamespaceBody::TsModuleBlock(block)) = &ts_mod.body {
        for member in &block.body {
            match member {
                ModuleItem::ModuleDecl(ModuleDecl::ExportDecl(export_decl)) => {
                    record_export_decl(
                        parsed,
                        content,
                        line_index,
                        dts_path,
                        export_decl,
                        &mut symbols,
                    );
                }
                ModuleItem::ModuleDecl(ModuleDecl::ExportDefaultDecl(default_decl)) => {
                    has_default = true;
                    let start = default_decl
                        .start()
                        .as_byte_index(StartSourcePos::START_SOURCE_POS);
                    let pos = line_index.offset_to_position(content, start);
                    let (d_doc, d_since) = leading_jsdoc(parsed, default_decl.start());
                    let sig = slice_signature(
                        content,
                        start,
                        default_decl
                            .end()
                            .as_byte_index(StartSourcePos::START_SOURCE_POS),
                    );
                    default_export = Some(DefaultExportDoc {
                        signature: sig,
                        doc: d_doc,
                        since: d_since,
                        dts_path: dts_path.to_owned(),
                        line: pos.line,
                        character: pos.character,
                    });
                }
                ModuleItem::ModuleDecl(ModuleDecl::ExportDefaultExpr(default_expr)) => {
                    has_default = true;
                    let start = default_expr
                        .start()
                        .as_byte_index(StartSourcePos::START_SOURCE_POS);
                    let pos = line_index.offset_to_position(content, start);
                    let (d_doc, d_since) = leading_jsdoc(parsed, default_expr.start());
                    let sig = slice_signature(
                        content,
                        start,
                        default_expr
                            .end()
                            .as_byte_index(StartSourcePos::START_SOURCE_POS),
                    );
                    default_export = Some(DefaultExportDoc {
                        signature: sig,
                        doc: d_doc,
                        since: d_since,
                        dts_path: dts_path.to_owned(),
                        line: pos.line,
                        character: pos.character,
                    });
                }
                ModuleItem::ModuleDecl(ModuleDecl::ExportNamed(named)) if named.src.is_none() => {
                    let item_start = named
                        .start()
                        .as_byte_index(StartSourcePos::START_SOURCE_POS);
                    let pos = line_index.offset_to_position(content, item_start);
                    let (n_doc, n_since) = leading_jsdoc(parsed, named.start());
                    for spec in &named.specifiers {
                        if let ExportSpecifier::Named(n) = spec {
                            let exported_name = match &n.exported {
                                Some(exp) => module_export_name_str(exp),
                                None => module_export_name_str(&n.orig),
                            };
                            if exported_name == "default" {
                                has_default = true;
                            } else {
                                let is_type = named.type_only || n.is_type_only;
                                symbols.entry(exported_name.clone()).or_insert_with(|| {
                                    ExportedSymbol {
                                        name: exported_name.clone(),
                                        kind: if is_type {
                                            SymbolKind::Type
                                        } else {
                                            SymbolKind::Constant
                                        },
                                        is_type_only: is_type,
                                        signature: format!("export {{ {exported_name} }};"),
                                        doc: n_doc.clone(),
                                        since: n_since.clone(),
                                        dts_path: dts_path.to_owned(),
                                        line: pos.line,
                                        character: pos.character,
                                    }
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Some(ModuleDoc {
        specifier,
        dts_path: dts_path.to_owned(),
        line: mod_pos.line,
        character: mod_pos.character,
        doc,
        since,
        has_default,
        default_export,
        symbols,
    })
}

fn record_export_decl(
    parsed: &deno_ast::ParsedSource,
    content: &str,
    line_index: &LineIndex,
    dts_path: &str,
    export_decl: &ExportDecl,
    symbols: &mut BTreeMap<String, ExportedSymbol>,
) {
    let decl_start = export_decl
        .start()
        .as_byte_index(StartSourcePos::START_SOURCE_POS);
    let decl_end = export_decl
        .end()
        .as_byte_index(StartSourcePos::START_SOURCE_POS);
    let (doc, since) = leading_jsdoc(parsed, export_decl.start());
    let signature = slice_signature(content, decl_start, decl_end);

    match &export_decl.decl {
        Decl::Fn(fn_decl) => {
            let name = fn_decl.ident.sym.to_string();
            let pos = line_index.offset_to_position(
                content,
                fn_decl
                    .ident
                    .start()
                    .as_byte_index(StartSourcePos::START_SOURCE_POS),
            );
            upsert_symbol(
                symbols,
                ExportedSymbol {
                    name,
                    kind: SymbolKind::Function,
                    is_type_only: false,
                    signature,
                    doc,
                    since,
                    dts_path: dts_path.to_owned(),
                    line: pos.line,
                    character: pos.character,
                },
            );
        }
        Decl::Class(class_decl) => {
            let name = class_decl.ident.sym.to_string();
            let pos = line_index.offset_to_position(
                content,
                class_decl
                    .ident
                    .start()
                    .as_byte_index(StartSourcePos::START_SOURCE_POS),
            );
            upsert_symbol(
                symbols,
                ExportedSymbol {
                    name,
                    kind: SymbolKind::Class,
                    is_type_only: false,
                    signature,
                    doc,
                    since,
                    dts_path: dts_path.to_owned(),
                    line: pos.line,
                    character: pos.character,
                },
            );
        }
        Decl::Var(var_decl) => {
            for declarator in &var_decl.decls {
                if let Pat::Ident(binding) = &declarator.name {
                    let name = binding.id.sym.to_string();
                    let pos = line_index.offset_to_position(
                        content,
                        binding
                            .id
                            .start()
                            .as_byte_index(StartSourcePos::START_SOURCE_POS),
                    );
                    upsert_symbol(
                        symbols,
                        ExportedSymbol {
                            name,
                            kind: SymbolKind::Constant,
                            is_type_only: false,
                            signature: signature.clone(),
                            doc: doc.clone(),
                            since: since.clone(),
                            dts_path: dts_path.to_owned(),
                            line: pos.line,
                            character: pos.character,
                        },
                    );
                }
            }
        }
        Decl::TsInterface(iface) => {
            let name = iface.id.sym.to_string();
            let pos = line_index.offset_to_position(
                content,
                iface
                    .id
                    .start()
                    .as_byte_index(StartSourcePos::START_SOURCE_POS),
            );
            upsert_symbol(
                symbols,
                ExportedSymbol {
                    name,
                    kind: SymbolKind::Interface,
                    is_type_only: true,
                    signature,
                    doc,
                    since,
                    dts_path: dts_path.to_owned(),
                    line: pos.line,
                    character: pos.character,
                },
            );
        }
        Decl::TsTypeAlias(alias) => {
            let name = alias.id.sym.to_string();
            let pos = line_index.offset_to_position(
                content,
                alias
                    .id
                    .start()
                    .as_byte_index(StartSourcePos::START_SOURCE_POS),
            );
            upsert_symbol(
                symbols,
                ExportedSymbol {
                    name,
                    kind: SymbolKind::Type,
                    is_type_only: true,
                    signature,
                    doc,
                    since,
                    dts_path: dts_path.to_owned(),
                    line: pos.line,
                    character: pos.character,
                },
            );
        }
        Decl::TsEnum(ts_enum) => {
            let name = ts_enum.id.sym.to_string();
            let pos = line_index.offset_to_position(
                content,
                ts_enum
                    .id
                    .start()
                    .as_byte_index(StartSourcePos::START_SOURCE_POS),
            );
            upsert_symbol(
                symbols,
                ExportedSymbol {
                    name,
                    kind: SymbolKind::Type,
                    is_type_only: ts_enum.is_const,
                    signature,
                    doc,
                    since,
                    dts_path: dts_path.to_owned(),
                    line: pos.line,
                    character: pos.character,
                },
            );
        }
        Decl::TsModule(ts_ns) => {
            if let TsModuleName::Ident(ident) = &ts_ns.id {
                let name = ident.sym.to_string();
                let pos = line_index.offset_to_position(
                    content,
                    ident
                        .start()
                        .as_byte_index(StartSourcePos::START_SOURCE_POS),
                );
                upsert_symbol(
                    symbols,
                    ExportedSymbol {
                        name,
                        kind: SymbolKind::Type,
                        is_type_only: false,
                        signature,
                        doc,
                        since,
                        dts_path: dts_path.to_owned(),
                        line: pos.line,
                        character: pos.character,
                    },
                );
            }
        }
        Decl::Using(_) => {}
    }
}

fn upsert_symbol(symbols: &mut BTreeMap<String, ExportedSymbol>, entry: ExportedSymbol) {
    match symbols.get_mut(&entry.name) {
        Some(existing) => {
            // Merge overloaded function signatures while keeping the first declaration position.
            if !existing.signature.contains(&entry.signature) {
                existing.signature.push('\n');
                existing.signature.push_str(&entry.signature);
            }
            if existing.doc.is_none() {
                existing.doc = entry.doc;
            }
            if existing.since.is_none() {
                existing.since = entry.since;
            }
        }
        None => {
            symbols.insert(entry.name.clone(), entry);
        }
    }
}

fn module_export_name_str(name: &ModuleExportName) -> String {
    match name {
        ModuleExportName::Ident(ident) => ident.sym.to_string(),
        ModuleExportName::Str(s) => s.value.to_string_lossy().into_owned(),
    }
}

fn leading_jsdoc(
    parsed: &deno_ast::ParsedSource,
    pos: deno_ast::SourcePos,
) -> (Option<String>, Option<String>) {
    let Some(comments) = parsed.comments().get_leading(pos) else {
        return (None, None);
    };
    for comment in comments.iter().rev() {
        if comment.kind == CommentKind::Block && comment.text.starts_with('*') {
            return parse_jsdoc(&comment.text);
        }
    }
    (None, None)
}

fn parse_jsdoc(raw: &str) -> (Option<String>, Option<String>) {
    let body = raw.strip_prefix('*').unwrap_or(raw);
    let mut lines = Vec::new();
    let mut since: Option<String> = None;

    for line in body.lines() {
        let trimmed = line.trim();
        let cleaned = if let Some(after_star) = trimmed.strip_prefix('*') {
            after_star.strip_prefix(' ').unwrap_or(after_star)
        } else {
            trimmed
        };
        if let Some(rest) = cleaned.strip_prefix("@since") {
            let ver = rest.trim();
            if !ver.is_empty() && since.is_none() {
                since = Some(ver.to_owned());
            }
            continue;
        }
        lines.push(cleaned);
    }

    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }

    let doc = if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    };
    (doc, since)
}

fn slice_signature(content: &str, start: usize, end: usize) -> String {
    let start = start.min(content.len());
    let end = end.min(content.len()).max(start);
    let raw = &content[start..end];
    // For block declarations (classes, interfaces), keep only the header up to `{`.
    let head = if raw.starts_with("export class ")
        || raw.starts_with("export abstract class ")
        || raw.starts_with("export interface ")
        || raw.starts_with("export enum ")
    {
        match raw.find('{') {
            Some(brace) => raw[..brace].trim_end(),
            None => raw.trim(),
        }
    } else {
        raw.trim()
    };

    // Dedent common 2-space indentation inside `declare module { ... }`.
    let lines: Vec<&str> = head
        .lines()
        .map(|l| l.strip_prefix("  ").unwrap_or(l))
        .collect();
    let joined = lines.join("\n");
    const MAX_SIG_CHARS: usize = 512;
    if joined.chars().count() > MAX_SIG_CHARS {
        let truncated: String = joined.chars().take(MAX_SIG_CHARS).collect();
        format!("{truncated}...")
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use vaeljs_dts::{Profile, expected_exports};

    use super::*;

    #[test]
    fn indexes_all_v8_vael_and_node_modules_matching_expected_exports() {
        let index = DtsIndex::build_v8();
        let vael_count = index.vael_specifiers().count();
        let node_count = index.node_specifiers().count();
        assert_eq!(vael_count, 102, "expected 102 V8 vael:* modules");
        let documented_node = expected_exports(Profile::V8)
            .iter()
            .filter(|module| module.specifier.starts_with("node:"))
            .count();
        assert_eq!(node_count, documented_node);
        assert_eq!(index.modules().len(), vael_count + node_count);

        for expected in expected_exports(Profile::V8) {
            let mod_doc = index
                .module(expected.specifier)
                .unwrap_or_else(|| panic!("missing module {}", expected.specifier));
            assert_eq!(
                mod_doc.has_default, expected.has_default,
                "{}",
                expected.specifier
            );
            assert!(
                mod_doc.doc.is_some(),
                "missing JSDoc on {}",
                expected.specifier
            );
            assert!(
                mod_doc.since.is_some(),
                "missing @since on {}",
                expected.specifier
            );
            for export_name in expected.exports {
                assert!(
                    mod_doc.symbols.contains_key(*export_name),
                    "missing symbol `{export_name}` in `{}`",
                    expected.specifier
                );
            }
        }

        // Verify zero duplicate or missing node:* modules vs canonical list.
        let node_set: BTreeSet<&str> = index.node_specifiers().collect();
        for canonical in vaeljs_node_core::canonical::SUPPORTED_NODE_MODULES {
            assert!(node_set.contains(canonical), "missing {canonical}");
        }
        assert!(index.module("node:constants").is_some());
        assert!(index.module("node:v8").is_some());
        assert!(index.module("node:vm").is_some());
    }

    #[test]
    fn extracts_symbol_signature_doc_since_and_line() {
        let index = DtsIndex::build_v8();
        let fs_mod = index.module("vael:fs").expect("vael:fs");
        let sym = fs_mod.symbols.get("readTextFile").expect("readTextFile");
        assert_eq!(sym.kind, SymbolKind::Function);
        assert_eq!(sym.dts_path, "vael/fs.d.ts");
        assert!(sym.signature.contains("export function readTextFile"));
        assert!(sym.doc.as_deref().unwrap_or("").contains("UTF-8"));
        assert_eq!(sym.since.as_deref(), Some("0.0.0-alpha.0"));
        assert!(sym.line > 0);
    }

    #[test]
    fn indexes_lite_profile_modules() {
        let index = DtsIndex::build(Profile::Lite);
        assert_eq!(index.vael_specifiers().count(), 94);
        let supported = vaeljs_node_core::canonical::SUPPORTED_LITE_NODE_MODULES;
        let node_set: BTreeSet<&str> = index.node_specifiers().collect();
        for canonical in supported {
            assert!(node_set.contains(canonical), "missing {canonical}");
        }
        // Declarations are feature-independent, so `node:quic` and `node:http2`
        // are typed on Lite even when a particular native build omits them.
        assert!(node_set.contains("node:quic"));
        let dgram = index
            .module("node:dgram")
            .expect("node:dgram indexed for Lite");
        assert!(dgram.has_default);
        assert!(dgram.symbols.contains_key("createSocket"));
        assert!(dgram.symbols.contains_key("Socket"));
        assert!(index.module("node:sqlite").is_some());
        assert!(index.module("vael:fs").is_some());
        assert!(index.module("vael:keepass").is_some());
        assert!(index.module("vael:html").is_some());
        assert!(index.module("vael:db").is_none());
        assert!(index.module("vael:error").is_some());
        assert!(index.module("vael:results").is_some());
        assert!(index.module("vael:concurrency").is_some());
        assert!(index.module("vael:resilience").is_some());
        assert!(index.module("vael:resilience/http").is_some());
        assert!(index.module("node:fs").is_some());
        assert!(index.module("node:fs/promises").is_some());
        assert!(index.module("node:timers").is_some());
        assert!(index.module("node:timers/promises").is_some());
        assert!(index.module("node:constants").is_some());
        assert!(index.module("node:v8").is_some());
        assert!(index.module("node:vm").is_some());
    }

    #[test]
    fn indexes_wave5_foundation_modules_and_symbols() {
        let index = DtsIndex::build_v8();
        let expected_modules = [
            (
                "vael:error",
                "vael/error.d.ts",
                "TaggedError",
                SymbolKind::Function,
            ),
            (
                "vael:results",
                "vael/results.d.ts",
                "gen",
                SymbolKind::Function,
            ),
            (
                "vael:concurrency",
                "vael/concurrency.d.ts",
                "Scope",
                SymbolKind::Class,
            ),
            (
                "vael:resilience",
                "vael/resilience.d.ts",
                "Pipeline",
                SymbolKind::Class,
            ),
            (
                "vael:resilience/http",
                "vael/resilience/http.d.ts",
                "retryAfter",
                SymbolKind::Function,
            ),
        ];

        for (specifier, dts_path, symbol_name, expected_kind) in expected_modules {
            let mod_doc = index
                .module(specifier)
                .unwrap_or_else(|| panic!("missing module {specifier}"));
            assert_eq!(mod_doc.dts_path, dts_path);
            assert_eq!(mod_doc.since.as_deref(), Some("0.0.0-alpha.5"));

            let sym = mod_doc
                .symbols
                .get(symbol_name)
                .unwrap_or_else(|| panic!("missing symbol {symbol_name} in {specifier}"));
            assert_eq!(sym.kind, expected_kind);
            assert_eq!(sym.dts_path, dts_path);
            assert_eq!(sym.since.as_deref(), Some("0.0.0-alpha.5"));
        }
    }
}
