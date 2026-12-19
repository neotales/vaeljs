//! Confined CommonJS host for the V8 runtime.
//!
//! Rust resolves and confines. The shared `NPM_CJS_RUNTIME_SOURCE` evaluates.
//! The runtime object is created once per isolate and is not installed on
//! `globalThis`.

use std::cell::RefCell;
#[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use deno_core::JsRuntime;
use deno_core::OpState;
use deno_core::op2;
#[cfg(feature = "npm")]
use deno_core::url::Url;
use deno_core::v8;
use serde::Serialize;
#[cfg(feature = "npm")]
use vaeljs_module_policy::NpmLoadKind;
use vaeljs_node_core::canonical::is_known_bare_node_module;
use vaeljs_node_core::{NPM_CJS_RUNTIME_SOURCE, NPM_CJS_RUNTIME_SPECIFIER};
#[cfg(feature = "npm")]
use vaeljs_npm::{NpmCjsTarget, NpmResolvedFile};

#[cfg(feature = "npm")]
use crate::npm_loader::NpmLoader;

/// Locked runtime specifier. Not a public builtin.
pub(crate) const RUNTIME_SPECIFIER: &str = NPM_CJS_RUNTIME_SPECIFIER;
/// Backstop bound on remembered authorized ids (NMOD-21).
const MAX_AUTHORIZED_IDS: usize = 16384;
const RUNTIME_EXPORT_GLOBAL: &str = "__vaelCjsRequireNpm";
const RUNTIME_OBJECT_GLOBAL: &str = "__vaelCjsRuntimeObject";
/// Confinement for one `require(esm)` load.
///
/// `active_root` is the one canonical `npm://` URL `prepare_require_esm` is
/// loading. `op_import_sync` resolves that URL with referrer `"."`. The guard
/// clears it when the load finishes, including on panic. `confined_urls` stays
/// for the isolate lifetime so a dynamic `import("vael:*")` from a noted module
/// is still refused after `require()` returns. It is not a second resolver:
/// a child `import "npm://other-instance/..."` is not this root.
pub(crate) struct RequireEsmScope {
    #[cfg(feature = "npm")]
    confined_urls: RefCell<HashSet<String>>,
    /// `npm://` URLs of CommonJS files this isolate actually loaded.
    ///
    /// Batch 7B-1 stamps V8 CJS scripts with `//# sourceURL=npm://...`,
    /// so a dynamic `import()` issued from inside such a file arrives at
    /// the loader with the package URL as referrer instead of the
    /// synthetic `<vaeljs:npm-cjs>` name. Recording the loaded IDs lets
    /// the loader confine those referrers exactly like the synthetic
    /// one (fail-closed before JSR/host-module resolution).
    #[cfg(feature = "npm")]
    confined_cjs_urls: RefCell<HashSet<String>>,
    active_root: RefCell<Option<String>>,
    npm_cjs_loaded: std::cell::Cell<bool>,
    /// Set when `confined_cjs_urls` hits `MAX_AUTHORIZED_IDS`; from then on
    /// every `npm://` referrer is confined (fail closed, Sec M3).
    #[cfg(feature = "npm")]
    cjs_overflowed: std::cell::Cell<bool>,
    /// Canonical referrer of every CJS module loaded through
    /// `load_host`/`op_npm_cjs_eval_function`, regardless of extension
    /// (`.js`, `.cjs`, or extensionless) or origin (`npm://` URL or
    /// local path id). Worker-spawn stack inspection confines frames
    /// whose script name is a member of this set (Lite parity:
    /// `loaded_cjs`). This is deliberately separate from
    /// `confined_cjs_urls`: the loader's dynamic-import confinement
    /// keys on the latter (`npm://` only), so recording local CJS
    /// ids here does not change what local CJS may `import()`.
    /// Not gated on the `npm` feature: local CJS loads (and their
    /// worker confinement) work in node-compat-only builds.
    loaded_cjs: RefCell<HashSet<String>>,
    /// Set when `loaded_cjs` hits `MAX_AUTHORIZED_IDS`; from then on
    /// every non-ESM (`file://`) frame is confined (fail closed).
    loaded_cjs_overflowed: std::cell::Cell<bool>,
}

/// How `op_import_sync`'s root resolve (referrer `"."`) should treat `specifier`.
#[cfg(feature = "npm")]
pub(crate) enum RequireEsmRootResolve {
    /// Not the synchronous require(esm) root resolve. Use the normal resolver.
    Pass,
    /// This is the one URL `prepare_require_esm` is loading.
    Accept,
    /// Another specifier reached `op_import_sync` while that load is active.
    Refuse,
}

/// Clears `active_root` when dropped, including the panic path.
pub(crate) struct RequireEsmActiveGuard {
    scope: Rc<RequireEsmScope>,
}

impl Drop for RequireEsmActiveGuard {
    fn drop(&mut self) {
        *self.scope.active_root.borrow_mut() = None;
    }
}

impl RequireEsmActiveGuard {
    #[cfg(feature = "npm")]
    fn arm(scope: &Rc<RequireEsmScope>, root: &str) -> Self {
        *scope.active_root.borrow_mut() = Some(root.to_owned());
        Self {
            scope: Rc::clone(scope),
        }
    }
}

/// Match `cjs_local::path_id` without depending on the host OS: strip a
/// `\\?\` verbatim prefix from a Windows drive path so the verbatim and
/// regular-drive spellings of one local CJS id compare equal. Leave UNC
/// paths and every non-Windows string intact (Lite parity).
fn strip_verbatim_disk_prefix(id: &str) -> &str {
    if let Some(rest) = id.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return rest;
        }
    }
    id
}

impl RequireEsmScope {
    fn new() -> Self {
        Self {
            #[cfg(feature = "npm")]
            confined_urls: RefCell::new(HashSet::new()),
            #[cfg(feature = "npm")]
            confined_cjs_urls: RefCell::new(HashSet::new()),
            active_root: RefCell::new(None),
            npm_cjs_loaded: std::cell::Cell::new(false),
            #[cfg(feature = "npm")]
            cjs_overflowed: std::cell::Cell::new(false),
            loaded_cjs: RefCell::new(HashSet::new()),
            loaded_cjs_overflowed: std::cell::Cell::new(false),
        }
    }

    /// Whether imports from `referrer` must stay inside the require(esm) graph.
    ///
    /// Only URLs noted by prepare (and children resolved from those referrers)
    /// are confined. The active flag does not confine every `npm://` string.
    pub(crate) fn confines(&self, referrer: &str) -> bool {
        #[cfg(feature = "npm")]
        {
            referrer.starts_with("npm://") && self.confined_urls.borrow().contains(referrer)
        }
        #[cfg(not(feature = "npm"))]
        {
            let _ = referrer;
            false
        }
    }

    #[cfg(feature = "npm")]
    pub(crate) fn note(&self, url: &str) {
        if url.starts_with("npm://") {
            self.confined_urls.borrow_mut().insert(url.to_owned());
        }
    }

    /// Records a loaded CJS `npm://` module id as a confined referrer.
    /// Bounded by the same backstop as authorized ids (NMOD-21).
    /// No-op without the `npm` feature, where no `npm://` URL can load.
    pub(crate) fn note_confined_cjs(&self, url: &str) {
        #[cfg(feature = "npm")]
        if url.starts_with("npm://") {
            let mut set = self.confined_cjs_urls.borrow_mut();
            if set.len() < MAX_AUTHORIZED_IDS {
                set.insert(url.to_owned());
            } else if !set.contains(url) {
                // Fail closed: once the recorded set saturates, confine
                // every later `npm://` referrer instead of silently
                // leaving it unconfined (Sec M3).
                self.cjs_overflowed.set(true);
            }
        }
        #[cfg(not(feature = "npm"))]
        {
            let _ = url;
        }
    }

    /// Whether `referrer` is a recorded loaded-CJS `npm://` URL.
    #[cfg(feature = "npm")]
    pub(crate) fn confines_cjs(&self, referrer: &str) -> bool {
        (self.cjs_overflowed.get() && referrer.starts_with("npm://"))
            || self.confined_cjs_urls.borrow().contains(referrer)
    }

    #[cfg(feature = "npm")]
    fn has_confined_cjs(&self) -> bool {
        !self.confined_cjs_urls.borrow().is_empty()
    }

    /// Record a loaded CJS module's canonical referrer (the id its
    /// wrapper is evaluated under): an `npm://` URL for package CJS,
    /// a plain local path id (`/tmp/root/helper.cjs`, `C:\root\helper.cjs`)
    /// for confined local CJS. Bounded by the same backstop as
    /// authorized ids (NMOD-21); saturating it latches fail-closed
    /// (see `confines_loaded_cjs`).
    pub(crate) fn note_cjs_module(&self, id: &str) {
        let mut loaded = self.loaded_cjs.borrow_mut();
        for variant in [id, strip_verbatim_disk_prefix(id)] {
            if loaded.len() < MAX_AUTHORIZED_IDS {
                loaded.insert(variant.to_owned());
            } else if !loaded.contains(variant) {
                self.loaded_cjs_overflowed.set(true);
            }
        }
    }

    /// Whether `referrer` is a recorded loaded-CJS id. ESM modules
    /// arrive from the loader as `file://` URLs and never match a
    /// recorded CJS id (local CJS ids are plain paths, package CJS
    /// ids are `npm://` URLs), so an ordinary ESM caller stays
    /// spawn-capable after merely loading a confined CJS module.
    /// Once the recorded set saturates, every non-`file://` frame
    /// is confined instead of silently unconfined (fail closed).
    pub(crate) fn confines_loaded_cjs(&self, referrer: &str) -> bool {
        let loaded = self.loaded_cjs.borrow();
        loaded.contains(referrer)
            || loaded.contains(strip_verbatim_disk_prefix(referrer))
            || (self.loaded_cjs_overflowed.get() && !referrer.starts_with("file://"))
    }

    /// Any CJS module recorded via `note_cjs_module` (including the
    /// `op_npm_cjs_eval_function` path, which sets no other flag).
    pub(crate) fn has_loaded_cjs(&self) -> bool {
        self.loaded_cjs_overflowed.get() || !self.loaded_cjs.borrow().is_empty()
    }

    pub(crate) fn note_npm_cjs_loaded(&self) {
        self.npm_cjs_loaded.set(true);
    }

    pub(crate) fn has_confined(&self) -> bool {
        #[cfg(feature = "npm")]
        let has_urls = !self.confined_urls.borrow().is_empty() || self.has_confined_cjs();
        #[cfg(not(feature = "npm"))]
        let has_urls = false;
        self.npm_cjs_loaded.get() || self.active_root.borrow().is_some() || has_urls
    }

    /// Whether `referrer` is the `"."` root resolve while `active_root` is armed.
    #[cfg(feature = "npm")]
    pub(crate) fn is_active_root_referrer(&self, referrer: &str) -> bool {
        referrer == "." && self.active_root.borrow().is_some()
    }

    /// Root `op_import_sync` resolve. Only the prepared URL is accepted.
    #[cfg(feature = "npm")]
    pub(crate) fn root_resolve(&self, referrer: &str, specifier: &str) -> RequireEsmRootResolve {
        if referrer != "." {
            return RequireEsmRootResolve::Pass;
        }
        match self.active_root.borrow().as_deref() {
            Some(root) if root == specifier => RequireEsmRootResolve::Accept,
            Some(_) => RequireEsmRootResolve::Refuse,
            None => RequireEsmRootResolve::Pass,
        }
    }
}

/// Per-isolate CommonJS policy shared by the loader and host ops.
///
/// `capability_token` is captured once by the bootstrap closure. It is not
/// stored on `globalThis` and is not exported. Every `op_npm_cjs_*` op requires
/// it. `minted_facades` holds `npm://` URLs whose CJS facade this isolate's
/// loader actually emitted. `authorized` holds ids returned by `resolveCjs` or
/// accepted by `run_cjs_file`.
pub(crate) struct NpmCjsPolicy {
    #[cfg(feature = "npm")]
    pub(crate) npm: Option<Rc<NpmLoader>>,
    pub(crate) local_root: Option<PathBuf>,
    local_open: RefCell<Option<vaeljs_node_core::cjs_local::LocalCjsRoot>>,
    capability_token: String,
    minted_facades: Rc<RefCell<HashSet<String>>>,
    authorized: RefCell<HashSet<String>>,
    /// `npm://` URLs loaded through `require(esm)`. The module loader refuses
    /// `vael:*` from these referrers, including a later dynamic `import()`.
    require_esm: Rc<RequireEsmScope>,
    /// Holds the active root until `finish_require_esm`. Drop clears it.
    require_esm_guard: RefCell<Option<RequireEsmActiveGuard>>,
    local_cjs_loaded: std::cell::Cell<bool>,
    blocked_builtins: RefCell<HashSet<String>>,
}

impl NpmCjsPolicy {
    pub(crate) fn new(
        #[cfg(feature = "npm")] npm: Option<Rc<NpmLoader>>,
        local_root: Option<PathBuf>,
    ) -> Result<Self, String> {
        Ok(Self {
            #[cfg(feature = "npm")]
            npm,
            local_root,
            local_open: RefCell::new(None),
            capability_token: new_capability_token()?,
            minted_facades: Rc::new(RefCell::new(HashSet::new())),
            authorized: RefCell::new(HashSet::new()),
            require_esm: Rc::new(RequireEsmScope::new()),
            require_esm_guard: RefCell::new(None),
            local_cjs_loaded: std::cell::Cell::new(false),
            blocked_builtins: RefCell::new(HashSet::new()),
        })
    }

    pub(crate) fn has_local_cjs_loaded(&self) -> bool {
        self.local_cjs_loaded.get()
    }

    #[cfg(test)]
    pub(crate) fn set_local_cjs_loaded_for_test(&self) {
        self.local_cjs_loaded.set(true);
    }

    pub(crate) fn set_blocked_builtins(&self, blocked: Vec<String>) {
        *self.blocked_builtins.borrow_mut() = blocked.into_iter().collect();
    }

    fn builtin_allowed(&self, canonical: &str) -> bool {
        shipped_builtin(canonical)
            && !vaeljs_module_policy::is_builtin_blocked(
                canonical,
                self.blocked_builtins.borrow().iter().map(String::as_str),
            )
    }

    /// Marks `root` as the only `npm://` URL the following `op_import_sync` may load.
    #[cfg(feature = "npm")]
    fn arm_require_esm(&self, root: &str) {
        self.require_esm_guard.borrow_mut().take();
        let guard = RequireEsmActiveGuard::arm(&self.require_esm, root);
        *self.require_esm_guard.borrow_mut() = Some(guard);
    }

    /// Drops the active-root guard. Safe to call when no load is active.
    fn disarm_require_esm(&self) {
        self.require_esm_guard.borrow_mut().take();
    }

    /// Shared confinement set for `require(esm)` referrers.
    pub(crate) fn require_esm_scope(&self) -> Rc<RequireEsmScope> {
        Rc::clone(&self.require_esm)
    }

    /// Shared mint set so the module loader can record a facade it just emitted.
    #[cfg(feature = "npm")]
    pub(crate) fn minted_handle(&self) -> Rc<RefCell<HashSet<String>>> {
        Rc::clone(&self.minted_facades)
    }

    pub(crate) fn authorize(&self, id: &str) {
        let mut authorized = self.authorized.borrow_mut();
        if authorized.contains(id) {
            return;
        }
        // Backstop bound (NMOD-21): cache evictions prune ids via
        // `evict_authorized`; if a workload still churns past the cap,
        // drop the set wholesale. Every live load re-authorizes through
        // `resolveCjs` before reading, so this fails closed, never open.
        if authorized.len() >= MAX_AUTHORIZED_IDS {
            authorized.clear();
        }
        authorized.insert(id.to_owned());
    }

    /// Removes one authorized id (JS `require.cache` eviction, NMOD-21).
    pub(crate) fn evict_authorized(&self, id: &str) {
        self.authorized.borrow_mut().remove(id);
    }

    fn load_allowed(&self, id: &str) -> bool {
        self.minted_facades.borrow().contains(id) || self.authorized.borrow().contains(id)
    }

    fn npm_cjs_enabled(&self) -> bool {
        #[cfg(feature = "npm")]
        {
            self.npm.as_ref().is_some_and(|npm| npm.npm_cjs())
        }
        #[cfg(not(feature = "npm"))]
        {
            false
        }
    }

    fn token_ok(&self, presented: &str) -> bool {
        token_matches(&self.capability_token, presented)
    }

    fn local_root(
        &self,
    ) -> Result<Option<vaeljs_node_core::cjs_local::LocalCjsRoot>, CjsHostError> {
        let Some(path) = &self.local_root else {
            return Ok(None);
        };
        if let Some(open) = self.local_open.borrow().clone() {
            return Ok(Some(open));
        }
        let open =
            vaeljs_node_core::cjs_local::LocalCjsRoot::open(path).map_err(|err| CjsHostError {
                code: err.code,
                message: err.message,
            })?;
        *self.local_open.borrow_mut() = Some(open.clone());
        Ok(Some(open))
    }
}

struct NpmCjsRuntimeHandle(v8::Global<v8::Value>);

#[derive(Serialize)]
struct CjsOpDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dirname: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    error: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    /// Always present. A missing field would let `Object.prototype.allowed`
    /// satisfy `gate.allowed === true`.
    allowed: bool,
    #[serde(rename = "parentId", skip_serializing_if = "Option::is_none")]
    parent_id: Option<String>,
}

struct CjsHostError {
    code: &'static str,
    message: String,
}

fn dto_err(code: &str, message: impl Into<String>) -> CjsOpDto {
    CjsOpDto {
        kind: None,
        id: None,
        dirname: None,
        error: true,
        code: Some(code.to_owned()),
        message: Some(message.into()),
        source: None,
        allowed: false,
        parent_id: None,
    }
}

fn shipped_builtin(specifier: &str) -> bool {
    crate::node_compat::resolve_specifier(specifier).is_some()
}

fn unsupported_builtin(id: &str) -> CjsHostError {
    CjsHostError {
        code: "ERR_UNSUPPORTED",
        message: format!(
            "cannot require() `{id}`: Node.js built-in modules are not implemented for this specifier"
        ),
    }
}

/// Shipped-but-blocked built-ins report `ERR_ACCESS_DENIED` (matching
/// Lite), not "not implemented" (NSYS-03). `builtin_allowed` canonicalises
/// through the shared module policy, so the `node:sys`/`node:util` alias
/// is blocked/evaluated consistently on both engines.
fn builtin_denied(id: &str) -> CjsHostError {
    CjsHostError {
        code: "ERR_ACCESS_DENIED",
        message: format!("cannot require() `{id}`: built-in module is disabled"),
    }
}

fn builtin_error(policy: &NpmCjsPolicy, id: &str) -> CjsHostError {
    if shipped_builtin(id) && !policy.builtin_allowed(id) {
        builtin_denied(id)
    } else {
        unsupported_builtin(id)
    }
}

fn resolve_host(
    policy: &NpmCjsPolicy,
    parent: &str,
    specifier: &str,
) -> Result<CjsOpDto, CjsHostError> {
    if parent.starts_with("npm://") {
        #[cfg(not(feature = "npm"))]
        {
            let _ = (policy, specifier);
            return Err(CjsHostError {
                code: "ERR_UNSUPPORTED",
                message: "npm: CommonJS is not enabled in this build".to_owned(),
            });
        }
        #[cfg(feature = "npm")]
        {
            let Some(npm) = &policy.npm else {
                return Err(CjsHostError {
                    code: "ERR_UNSUPPORTED",
                    message: "npm: CommonJS is not enabled in this build".to_owned(),
                });
            };
            if !npm.npm_cjs() {
                return Err(CjsHostError {
                    code: "ERR_UNSUPPORTED",
                    message: "npm: CommonJS is disabled (--no-npm-cjs)".to_owned(),
                });
            }
            let parent_url = Url::parse(parent).map_err(|err| CjsHostError {
                code: "ERR_INVALID_ARG_VALUE",
                message: err.to_string(),
            })?;
            let target = match npm.resolve_cjs_specifier(
                &parent_url,
                specifier,
                is_known_bare_node_module,
            ) {
                Ok(target) => target,
                Err(err) => return Err(map_resolver_error(err)),
            };
            return match target {
                NpmCjsTarget::NodeBuiltin(id) => {
                    if policy.builtin_allowed(&id) {
                        Ok(CjsOpDto {
                            kind: Some("builtin".to_owned()),
                            id: Some(id),
                            dirname: None,
                            error: false,
                            code: None,
                            message: None,
                            source: None,
                            allowed: false,
                            parent_id: None,
                        })
                    } else {
                        Err(builtin_error(policy, &id))
                    }
                }
                NpmCjsTarget::File(file) => {
                    policy.authorize(file.url.as_str());
                    file_dto(file)
                }
            };
        }
    }
    let Some(root) = policy.local_root()? else {
        return Err(CjsHostError {
            code: "ERR_UNSUPPORTED",
            message: "local CommonJS is not enabled".to_owned(),
        });
    };
    let target = root
        .resolve(parent, specifier, is_known_bare_node_module)
        .map_err(|err| CjsHostError {
            code: err.code,
            message: err.message,
        })?;
    match target {
        vaeljs_node_core::cjs_local::LocalCjsTarget::NodeBuiltin(id) => {
            if policy.builtin_allowed(&id) {
                Ok(CjsOpDto {
                    kind: Some("builtin".to_owned()),
                    id: Some(id),
                    dirname: None,
                    error: false,
                    code: None,
                    message: None,
                    source: None,
                    allowed: false,
                    parent_id: None,
                })
            } else {
                Err(builtin_error(policy, &id))
            }
        }
        vaeljs_node_core::cjs_local::LocalCjsTarget::File { id, dirname, kind } => {
            policy.authorize(&id);
            Ok(CjsOpDto {
                kind: Some(match kind {
                    vaeljs_node_core::cjs_local::LocalCjsKind::Json => "json".to_owned(),
                    vaeljs_node_core::cjs_local::LocalCjsKind::Cjs => "cjs".to_owned(),
                    vaeljs_node_core::cjs_local::LocalCjsKind::Native => "native".to_owned(),
                }),
                id: Some(id),
                dirname: Some(dirname),
                error: false,
                code: None,
                message: None,
                source: None,
                allowed: false,
                parent_id: None,
            })
        }
    }
}

#[cfg(feature = "npm")]
fn file_dto(file: NpmResolvedFile) -> Result<CjsOpDto, CjsHostError> {
    let kind = match file.load_kind {
        NpmLoadKind::Json => "json",
        NpmLoadKind::CommonJs => "cjs",
        NpmLoadKind::Asset => {
            return Err(CjsHostError {
                code: "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED",
                message: format!(
                    "cannot require() non-executable asset `{}`: {}",
                    file.url,
                    asset_module_reason(&file.rel_path)
                ),
            });
        }
        NpmLoadKind::Esm(_) => "esm",
    };
    Ok(CjsOpDto {
        kind: Some(kind.to_owned()),
        id: Some(file.url.to_string()),
        dirname: Some(npm_dirname(&file.url)),
        error: false,
        code: None,
        message: None,
        source: None,
        allowed: false,
        parent_id: None,
    })
}

#[cfg(feature = "npm")]
fn map_resolver_error(err: vaeljs_npm::ResolverError) -> CjsHostError {
    let code = match &err {
        vaeljs_npm::ResolverError::DisallowedImport { .. } => "ERR_UNSUPPORTED",
        vaeljs_npm::ResolverError::Exports(inner) => match inner {
            vaeljs_npm::ExportsError::RequireEsm { .. } => "ERR_REQUIRE_ESM",
            vaeljs_npm::ExportsError::ExcludedNativeBinary { .. } => "ERR_UNSUPPORTED",
            _ => "ERR_MODULE_NOT_FOUND",
        },
        _ => "ERR_MODULE_NOT_FOUND",
    };
    CjsHostError {
        code,
        message: err.to_string(),
    }
}

fn load_host(policy: &NpmCjsPolicy, id: &str) -> Result<String, CjsHostError> {
    if id.starts_with("npm://") && !policy.npm_cjs_enabled() {
        return Err(CjsHostError {
            code: "ERR_UNSUPPORTED",
            message: "npm: CommonJS is disabled (--no-npm-cjs)".to_owned(),
        });
    }
    if !policy.load_allowed(id) {
        return Err(CjsHostError {
            code: "ERR_UNSUPPORTED",
            message: "access denied".to_owned(),
        });
    }
    if id.starts_with("npm://") {
        #[cfg(not(feature = "npm"))]
        {
            let _ = policy;
            return Err(CjsHostError {
                code: "ERR_UNSUPPORTED",
                message: "npm: CommonJS is not enabled in this build".to_owned(),
            });
        }
        #[cfg(feature = "npm")]
        {
            let Some(npm) = &policy.npm else {
                return Err(CjsHostError {
                    code: "ERR_UNSUPPORTED",
                    message: "npm: CommonJS is not enabled in this build".to_owned(),
                });
            };
            let url = Url::parse(id).map_err(|err| CjsHostError {
                code: "ERR_INVALID_ARG_VALUE",
                message: err.to_string(),
            })?;
            let (_file, bytes) = npm.load_classified(&url).map_err(|message| CjsHostError {
                code: "ERR_MODULE_NOT_FOUND",
                message,
            })?;
            policy.require_esm.note_npm_cjs_loaded();
            policy.require_esm.note_confined_cjs(id);
            policy.require_esm.note_cjs_module(id);
            return String::from_utf8(bytes).map_err(|_| CjsHostError {
                code: "ERR_UNSUPPORTED",
                message: "npm: CommonJS file is not valid UTF-8".to_owned(),
            });
        }
    }
    let Some(root) = policy.local_root()? else {
        return Err(CjsHostError {
            code: "ERR_UNSUPPORTED",
            message: "local CommonJS is not enabled".to_owned(),
        });
    };
    let source = root.read_source(id).map_err(|err| CjsHostError {
        code: err.code,
        message: err.message,
    })?;
    policy.local_cjs_loaded.set(true);
    // The recorded id is the plain local path the wrapper is
    // compiled under (NMOD-04); worker-spawn stack inspection
    // confines frames carrying exactly that script name.
    policy.require_esm.note_cjs_module(id);
    Ok(source)
}

fn can_create(policy: &NpmCjsPolicy, filename: &str, caller: Option<&str>) -> CjsOpDto {
    #[cfg(feature = "npm")]
    if filename == "/"
        && caller.is_some_and(|caller| npm_caller_owns_file(policy, caller, Some(caller)))
    {
        return CjsOpDto {
            kind: None,
            id: None,
            dirname: Some("/".to_owned()),
            error: false,
            code: None,
            message: None,
            source: None,
            allowed: true,
            parent_id: Some("/".to_owned()),
        };
    }
    let owned = match vaeljs_node_core::url::confined_npm_filename(filename) {
        Ok(Some(owned)) => owned,
        // Not npm input at all: keep the raw text for the local-root check.
        Ok(None) => filename.to_owned(),
        // Looks like npm input but is malformed: fail closed rather than
        // re-parsing the raw text as a local path or URL.
        Err(_) => return denied_create(),
    };
    let filename = owned.as_str();
    if filename.starts_with("npm://") {
        #[cfg(feature = "npm")]
        let allowed = npm_caller_owns_file(policy, filename, caller);
        #[cfg(not(feature = "npm"))]
        let allowed = {
            let _ = (policy, caller);
            false
        };
        if allowed {
            return CjsOpDto {
                kind: None,
                id: None,
                dirname: Some(npm_dirname_str(filename)),
                error: false,
                code: None,
                message: None,
                source: None,
                allowed: true,
                parent_id: Some(filename.to_owned()),
            };
        }
        return CjsOpDto {
            kind: None,
            id: None,
            dirname: None,
            error: false,
            code: None,
            message: None,
            source: None,
            allowed: false,
            parent_id: None,
        };
    }
    let Ok(Some(root)) = policy.local_root() else {
        return denied_create();
    };
    if !root.caller_may_create_local(caller) {
        return denied_create();
    }
    match root.gate(filename) {
        Ok(Some((id, dirname))) => {
            policy.authorize(&id);
            CjsOpDto {
                kind: None,
                id: None,
                dirname: Some(dirname),
                error: false,
                code: None,
                message: None,
                source: None,
                allowed: true,
                parent_id: Some(id),
            }
        }
        _ => CjsOpDto {
            kind: None,
            id: None,
            dirname: None,
            error: false,
            code: None,
            message: None,
            source: None,
            allowed: false,
            parent_id: None,
        },
    }
}

#[cfg(feature = "npm")]
fn npm_dirname(url: &Url) -> String {
    npm_dirname_str(url.as_str())
}

fn npm_dirname_str(url: &str) -> String {
    match url.rfind('/') {
        Some(index) if index > 0 => url[..index].to_owned(),
        _ => url.to_owned(),
    }
}

fn policy_for_token(state: &OpState, token: &str) -> Option<Rc<NpmCjsPolicy>> {
    let policy = state.try_borrow::<Rc<NpmCjsPolicy>>()?;
    if !policy.token_ok(token) {
        return None;
    }
    Some(Rc::clone(policy))
}

#[op2]
#[serde]
pub(crate) fn op_npm_cjs_resolve(
    state: &mut OpState,
    #[string] token: String,
    #[string] parent: String,
    #[string] specifier: String,
) -> CjsOpDto {
    let Some(policy) = policy_for_token(state, &token) else {
        return dto_err("ERR_UNSUPPORTED", "access denied");
    };
    match resolve_host(&policy, &parent, &specifier) {
        Ok(dto) => dto,
        Err(err) => dto_err(err.code, err.message),
    }
}

#[op2]
#[serde]
pub(crate) fn op_npm_cjs_load(
    state: &mut OpState,
    #[string] token: String,
    #[string] id: String,
) -> CjsOpDto {
    let Some(policy) = policy_for_token(state, &token) else {
        return dto_err("ERR_UNSUPPORTED", "access denied");
    };
    match load_host(&policy, &id) {
        Ok(source) => CjsOpDto {
            kind: None,
            id: None,
            dirname: None,
            error: false,
            code: None,
            message: None,
            source: Some(source),
            allowed: false,
            parent_id: None,
        },
        Err(err) => dto_err(err.code, err.message),
    }
}

#[op2]
#[serde]
pub(crate) fn op_npm_cjs_can_create_require(
    scope: &mut v8::PinScope<'_, '_>,
    state: &mut OpState,
    #[string] token: String,
    #[string] filename: String,
) -> CjsOpDto {
    let Some(policy) = policy_for_token(state, &token) else {
        return dto_err("ERR_UNSUPPORTED", "access denied");
    };
    // Native frames. A script-supplied caller cannot satisfy this; V8 reads
    // the script name from C++ frame metadata, not Error.prepareStackTrace
    // and not `//# sourceURL=`.
    let caller = vaeljs_node_core::cjs_caller::public_caller(caller_url_from_stack(scope));
    can_create(&policy, &filename, Some(&caller))
}

/// Compiles a CJS wrapper function under its module origin (NMOD-04).
///
/// Token-gated like every other `op_npm_cjs_*` op: only the bootstrap
/// closure captured the token, so guest code cannot reach this binding.
/// `compile_function` never executes the body, matching the validation
/// contract the JS runtime already relies on. The origin name is the
/// canonical module id minted by the confined resolver, which is what
/// later lets the native-loader allowlist, the `createRequire`
/// caller walk, and worker-spawn confinement recognize
/// confined-CJS frames natively (instead of the previous blanket
/// eval-frame rejection). The filename is recorded in the
/// loaded-CJS set for the worker walk; recording alone grants no
/// load authority (the token, length, and parameter gates above
/// still decide whether anything compiles).
#[op2(reentrant)]
pub(crate) fn op_npm_cjs_eval_function<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[string] token: String,
    params: v8::Local<'s, v8::Array>,
    body: v8::Local<'s, v8::String>,
    #[string] filename: String,
) -> Option<v8::Local<'s, v8::Value>> {
    let Some(policy) = policy_for_token(state, &token) else {
        let message = v8::String::new(scope, "access denied")?;
        let exception = v8::Exception::error(scope, message);
        scope.throw_exception(exception);
        return None;
    };
    if filename.len() > 4096 || body.utf8_length(scope) > 17 * 1024 * 1024 {
        let message = v8::String::new(scope, "CJS wrapper source or filename exceeds its limit")?;
        let exception = v8::Exception::range_error(scope, message);
        scope.throw_exception(exception);
        return None;
    }
    if params.length() as usize > 64 {
        let message = v8::String::new(scope, "Too many CJS wrapper parameters")?;
        let exception = v8::Exception::range_error(scope, message);
        scope.throw_exception(exception);
        return None;
    }
    let mut args = Vec::with_capacity(params.length() as usize);
    for index in 0..params.length() {
        let name = v8::Local::<v8::String>::try_from(params.get_index(scope, index)?).ok()?;
        let text = name.to_rust_string_lossy(scope);
        // Internal wrapper parameters are fixed literals from the JS
        // runtime; refuse anything that could splice out of the list.
        if text.is_empty()
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$')
        {
            let message =
                v8::String::new(scope, "CJS wrapper parameter is not a simple identifier")?;
            let exception = v8::Exception::type_error(scope, message);
            scope.throw_exception(exception);
            return None;
        }
        args.push(name);
    }
    // Record the wrapper's origin id as a loaded CJS module (Lite's
    // `evalFunctionWithFilename` does the same): frames compiled
    // under this name are named, non-eval frames, so worker-spawn
    // confinement keys on this membership instead of provenance
    // marks they no longer carry. Reached only after the token and
    // parameter validation above, so guest-supplied names that
    // never pass those gates are not recorded.
    policy.require_esm.note_cjs_module(&filename);
    let resource_name = v8::String::new(scope, &filename)?;
    let origin = v8::ScriptOrigin::new(
        scope,
        resource_name.into(),
        0,
        0,
        false,
        -1,
        None,
        false,
        false,
        false,
        None,
    );
    let mut source = v8::script_compiler::Source::new(body, Some(&origin));
    v8::tc_scope!(let tc, scope);
    let result = v8::script_compiler::compile_function(
        tc,
        &mut source,
        &args,
        &[],
        v8::script_compiler::CompileOptions::NoCompileOptions,
        v8::script_compiler::NoCacheReason::NoReason,
    );
    if tc.has_caught() {
        tc.rethrow();
        return None;
    }
    result.map(Into::into)
}

/// Whether the native V8 caller is a trusted local script for the
/// `Module._cache` gate (C4): a `file:` frame or confined local CJS
/// body inside the local root. `npm://`, `node:vm`, eval, wasm, and
/// unknown frames fail closed via `caller_may_create_local`.
#[op2]
#[serde]
pub(crate) fn op_npm_cjs_is_trusted_local_caller(
    scope: &mut v8::PinScope<'_, '_>,
    state: &mut OpState,
    #[string] token: String,
) -> CjsOpDto {
    let Some(policy) = policy_for_token(state, &token) else {
        return denied_create();
    };
    let caller = vaeljs_node_core::cjs_caller::public_caller(caller_url_from_stack(scope));
    let trusted = matches!(policy.local_root(), Ok(Some(root))
        if root.caller_may_create_local(Some(&caller)));
    CjsOpDto {
        kind: None,
        id: None,
        dirname: None,
        error: false,
        code: None,
        message: None,
        source: None,
        allowed: trusted,
        parent_id: None,
    }
}

/// Drops one authorized id (called when the JS cache evicts a record),
/// so the authorization set does not grow for the isolate lifetime
/// (NMOD-21).
#[op2(fast)]
pub(crate) fn op_npm_cjs_evict_authorized(
    state: &mut OpState,
    #[string] token: String,
    #[string] id: String,
) {
    if let Some(policy) = policy_for_token(state, &token) {
        policy.evict_authorized(&id);
    }
}

fn caller_url_from_stack(scope: &mut v8::PinScope<'_, '_>) -> Option<String> {
    let trace = v8::StackTrace::current_stack_trace(scope, 16)?;
    let count = trace.get_frame_count().min(16);
    for index in 0..count {
        let frame = trace.get_frame(scope, index)?;
        // `eval` and `new Function` frames are `is_eval`. Do not walk past
        // them to the caller of that function. A missing script name is
        // the same class of frame: it is not a bootstrap script.
        // Confined CJS bodies are compiled with a native origin naming
        // their canonical id (NMOD-04), so their frames arrive here as
        // ordinary named frames. `get_script_name` does not honor
        // `//# sourceURL=`.
        if frame.is_wasm() {
            return None;
        }
        let script = frame.get_script_name(scope)?;
        let name = script.to_rust_string_lossy(scope);
        if vaeljs_node_core::cjs_caller::is_untrusted_frame(&name) {
            return None;
        }
        // Module evaluation can be marked eval while still natively naming
        // the npm:// script. A VM resource or sourceURL is not that identity.
        if frame.is_eval() && !name.starts_with("npm://") {
            return None;
        }
        // Skip only known bootstrap names, and only when the frame is not eval.
        if vaeljs_node_core::cjs_caller::is_internal_frame(&name) && !frame.is_eval() {
            continue;
        }
        return Some(name);
    }
    None
}

fn denied_create() -> CjsOpDto {
    CjsOpDto {
        kind: None,
        id: None,
        dirname: None,
        error: false,
        code: None,
        message: None,
        source: None,
        allowed: false,
        parent_id: None,
    }
}

#[cfg(feature = "npm")]
fn npm_caller_owns_file(policy: &NpmCjsPolicy, filename: &str, caller: Option<&str>) -> bool {
    let Some(caller) = caller
        .map(str::trim)
        .filter(|caller| caller.starts_with("npm://"))
    else {
        return false;
    };
    let Some(npm) = &policy.npm else {
        return false;
    };
    if !npm.npm_cjs() {
        return false;
    }
    let Ok(filename_url) = Url::parse(filename) else {
        return false;
    };
    let Ok(caller_url) = Url::parse(caller) else {
        return false;
    };
    npm.caller_owns_instance_file(&caller_url, &filename_url)
}

#[op2]
#[serde]
pub(crate) fn op_npm_cjs_allow_facade(
    state: &mut OpState,
    #[string] token: String,
    #[string] url: String,
) -> CjsOpDto {
    let Some(policy) = policy_for_token(state, &token) else {
        return dto_err("ERR_UNSUPPORTED", "access denied");
    };
    allow_facade(&policy, &url)
}

fn allow_facade(policy: &NpmCjsPolicy, url: &str) -> CjsOpDto {
    let allowed = url.starts_with("npm://")
        && policy.npm_cjs_enabled()
        && policy.minted_facades.borrow().contains(url);
    if allowed {
        policy.require_esm.note_npm_cjs_loaded();
        policy.require_esm.note_confined_cjs(url);
        CjsOpDto {
            kind: None,
            id: None,
            dirname: Some(npm_dirname_str(url)),
            error: false,
            code: None,
            message: None,
            source: None,
            allowed: true,
            parent_id: Some(url.to_owned()),
        }
    } else {
        CjsOpDto {
            kind: None,
            id: None,
            dirname: None,
            error: false,
            code: None,
            message: None,
            source: None,
            allowed: false,
            parent_id: None,
        }
    }
}

/// Returns whether `referrer` may import the locked runtime module.
///
/// Only a canonical `npm://` referrer is accepted. `npm:foo` (no `//`) and the
/// old `vael-npm-cjs:runner` name are not.
pub(crate) fn runtime_referrer_allowed(referrer: &str) -> bool {
    referrer.starts_with("npm://")
}

/// ESM source for `vael-npm-cjs:runtime`.
///
/// Exports `requireNpm` only. `runLocalCjsFile` and `createRequireForParent`
/// stay on the isolate runtime object and are not reachable through this module.
/// The binding is captured at install time; this source is the loader fallback
/// if evaluation happens before that capture is deleted.
pub(crate) fn runtime_module_source() -> String {
    format!(
        "const requireNpm = globalThis.{RUNTIME_EXPORT_GLOBAL};\ndelete globalThis.{RUNTIME_EXPORT_GLOBAL};\nexport {{ requireNpm }};\n"
    )
}

#[cfg(feature = "npm")]
pub(crate) struct CjsReexportFollow<'a> {
    pub(crate) resolve:
        &'a mut dyn FnMut(&str, &str) -> Option<vaeljs_module_policy::CjsReexportTarget>,
    pub(crate) read: &'a mut dyn FnMut(&str) -> Option<String>,
}

/// Turns classified npm bytes into either real ESM or a facade.
#[cfg(feature = "npm")]
pub(crate) fn source_for_kind(
    url: &str,
    bytes: Vec<u8>,
    file: &NpmResolvedFile,
    follow: CjsReexportFollow<'_>,
) -> Result<NpmBytes, String> {
    match &file.load_kind {
        NpmLoadKind::Esm(vaeljs_module_policy::ModuleFormat::JavaScript) => {
            Ok(NpmBytes::JavaScript(bytes))
        }
        NpmLoadKind::Esm(vaeljs_module_policy::ModuleFormat::TypeScript) => {
            Ok(NpmBytes::TypeScript(bytes))
        }
        NpmLoadKind::Json => Err(json_module_reason()),
        NpmLoadKind::Asset => Err(asset_module_reason(&file.rel_path)),
        NpmLoadKind::CommonJs => {
            let source = String::from_utf8(bytes)
                .map_err(|_| "npm: CommonJS file is not valid UTF-8".to_owned())?;
            if file.allows_esm_syntax_promotion() && looks_like_esm(&source) {
                return Ok(NpmBytes::JavaScript(source.into_bytes()));
            }
            let names = named_exports(url, &source, follow);
            Ok(NpmBytes::Facade(vaeljs_module_policy::render_cjs_facade(
                url, &names,
            )))
        }
    }
}

/// Bytes the engine module map should evaluate for an `npm://` URL.
#[cfg(feature = "npm")]
pub(crate) enum NpmBytes {
    /// Already ECMAScript, including a syntax-promoted `.js` file.
    JavaScript(Vec<u8>),
    /// TypeScript that the caller must strip.
    TypeScript(Vec<u8>),
    /// Generated ESM facade.
    Facade(String),
}

#[cfg(all(feature = "npm", feature = "cjs-exports"))]
fn looks_like_esm(source: &str) -> bool {
    vaeljs_module_policy::looks_like_esm_syntax(source)
}

#[cfg(all(feature = "npm", not(feature = "cjs-exports")))]
fn looks_like_esm(_source: &str) -> bool {
    false
}

/// Resolves one relative CJS re-export inside the same package without reading
/// child source bytes, debiting non-cached `package.json` metadata reads
/// against `budget`, or returns `None` on a miss.
///
/// Records the resolved [`NpmResolvedFile`] handle under its canonical URL so a
/// subsequent [`cjs_reexport_read`] performs one direct bounded CAS read instead
/// of re-running `classify_url` or re-reading manifest files.
#[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
pub(crate) fn cjs_reexport_resolve(
    npm: &crate::npm_loader::NpmLoader,
    resolved_files: &RefCell<HashMap<String, NpmResolvedFile>>,
    parent: &str,
    spec: &str,
    budget: &vaeljs_npm::CjsDiscoveryBudget,
) -> Option<vaeljs_module_policy::CjsReexportTarget> {
    if !(spec.starts_with("./") || spec.starts_with("../")) {
        return None;
    }
    let parent_url = Url::parse(parent).ok()?;
    let target = npm
        .resolve_cjs_specifier_with_budget(&parent_url, spec, |_| false, budget)
        .ok()?;
    let NpmCjsTarget::File(file) = target else {
        return None;
    };
    if !matches!(file.load_kind, NpmLoadKind::CommonJs) {
        return None;
    }
    let key = file.url.to_string();
    let declared_bytes = file.size;
    resolved_files.borrow_mut().insert(key.clone(), file);
    Some(vaeljs_module_policy::CjsReexportTarget {
        key,
        declared_bytes,
    })
}

/// Reads verified UTF-8 source for one canonical CJS re-export URL resolved by
/// [`cjs_reexport_resolve`] via a single bounded CAS read, with zero extra
/// `classify_url` or manifest reads.
#[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
pub(crate) fn cjs_reexport_read(
    npm: &crate::npm_loader::NpmLoader,
    resolved_files: &RefCell<HashMap<String, NpmResolvedFile>>,
    key: &str,
) -> Option<String> {
    let file = resolved_files.borrow_mut().remove(key)?;
    #[cfg(feature = "cjs-exports")]
    let max_bytes = vaeljs_module_policy::MAX_CJS_EXPORT_SOURCE_BYTES;
    #[cfg(not(feature = "cjs-exports"))]
    let max_bytes = 2 * 1024 * 1024;
    let bytes = npm.read_resolved_cjs_file(&file, max_bytes).ok()?;
    String::from_utf8(bytes).ok()
}

#[cfg(all(feature = "npm", feature = "cjs-exports"))]
fn named_exports(url: &str, source: &str, follow: CjsReexportFollow<'_>) -> Vec<String> {
    vaeljs_module_policy::named_exports_following_resolved(url, source, follow.resolve, follow.read)
}

#[cfg(all(feature = "npm", not(feature = "cjs-exports")))]
fn named_exports(_url: &str, _source: &str, _follow: CjsReexportFollow<'_>) -> Vec<String> {
    Vec::new()
}

/// Function that builds the one runtime object.
///
/// The caller passes the capability token as the only argument. The token is
/// captured by the host closures and is not stored on `globalThis` or returned.
/// The node module map must already be on `globalThis.__vaelNativeNodeModules`.
pub(crate) fn runtime_bootstrap_source() -> String {
    format!(
        r#"(function (capabilityToken) {{
  const root = globalThis.__vaelNativeNodeModules;
  const processMod = root["node:process"];
  const ops = Deno.core.ops;
  // Capture the native builtin lookup once, before user code. The factory and
  // `runtime.getBuiltinModule` must not re-read `process.getBuiltinModule` on
  // every call: a guest mutation could otherwise authorize a non-builtin for
  // the root require() or substitute a value another caller sees.
  const builtinLookup = processMod.getBuiltinModule;
  const reflectApply = Reflect.apply;
  const getBuiltin = (id) => reflectApply(builtinLookup, processMod, [id]);
  // Captured before deletion. User and npm code must not be able to call
  // `Deno.core.ops.op_import_sync("vael:fs")` or `op_import_sync_with_source`.
  const opImportSync = ops.op_import_sync;
  for (const name of ["op_import_sync", "op_import_sync_with_source"]) {{
    if (name in ops) {{
      if (delete ops[name] !== true || typeof ops[name] !== "undefined" || name in ops) {{
        throw new Error(`cannot delete Deno.core.ops.${{name}}`);
      }}
    }}
  }}
  const factory = {factory};
  function throwCoded(result) {{
    if (result && result.error === true) {{
      const err = new Error(result.message || "cjs host error");
      err.code = result.code || "ERR_UNSUPPORTED";
      throw err;
    }}
    return result;
  }}
  const runtime = factory({{
    resolveCjs(parent, spec) {{
      return throwCoded(ops.op_npm_cjs_resolve(capabilityToken, parent, spec));
    }},
    requireEsm(id) {{
      throwCoded(ops.op_npm_cjs_prepare_require_esm(capabilityToken, id));
      try {{
        return opImportSync(id);
      }} catch (err) {{
        if (err && typeof err === "object") {{
          const text = String(err.message || err);
          if (!err.code || err.code === "ERR_REQUIRE_ESM") {{
            if (/while it is evaluating/.test(text) || /Cannot require\(\) ES Module .* in a cycle/i.test(text)) err.code = "ERR_REQUIRE_CYCLE";
            else if (/top-level await|ERR_REQUIRE_ASYNC_MODULE/i.test(text)) {{
              err.code = "ERR_REQUIRE_ASYNC_MODULE";
            }} else if (!err.code) err.code = "ERR_REQUIRE_ESM";
          }}
        }}
        throw err;
      }} finally {{
        ops.op_npm_cjs_finish_require_esm(capabilityToken);
      }}
    }},
    loadCjsSource(id) {{
      const loaded = throwCoded(ops.op_npm_cjs_load(capabilityToken, id));
      if (!loaded || typeof loaded.source !== "string") {{
        throw new Error("cjsHost.loadCjsSource must return a string");
      }}
      return loaded.source;
    }},
    npmFilePath(id) {{
      return ops.op_node_url_file_to_path(id);
    }},
    canCreateRequire(filename) {{
      // Caller comes from the native V8 stack inside the op, not this argument.
      return ops.op_npm_cjs_can_create_require(capabilityToken, filename);
    }},
    evalFunctionWithFilename(params, body, filename) {{
      // Compile-only (never executes) under the module origin; see
      // `op_npm_cjs_eval_function`.
      return ops.op_npm_cjs_eval_function(capabilityToken, params, body, filename);
    }},
    evictAuthorized(id) {{
      ops.op_npm_cjs_evict_authorized(capabilityToken, id);
    }},
    isTrustedLocalCaller() {{
      return ops.op_npm_cjs_is_trusted_local_caller(capabilityToken).allowed === true;
    }},
    allowFacade(url) {{
      return ops.op_npm_cjs_allow_facade(capabilityToken, url);
    }},
  }}, getBuiltin);
  runtime.getBuiltinModule = getBuiltin;
  return runtime;
}})"#,
        factory = NPM_CJS_RUNTIME_SOURCE
    )
}

/// Builds the runtime, wires `createRequire`, and registers the locked module.
///
/// `globalThis.__vaelNativeNodeModules` must still be installed.
pub(crate) fn install_runtime(js: &mut JsRuntime) -> Result<(), String> {
    let token = {
        let state = js.op_state();
        let state = state.borrow();
        state
            .try_borrow::<Rc<NpmCjsPolicy>>()
            .map(|policy| policy.capability_token.clone())
            .ok_or_else(|| "CommonJS policy is not installed".to_owned())?
    };
    let runtime = js.execute_script("<vaeljs:npm-cjs>", runtime_bootstrap_script(&token));
    let runtime = runtime.map_err(|err| err.to_string())?;
    store_runtime(&mut js.op_state().borrow_mut(), runtime);
    wire_create_require(js)?;
    register_require_npm_module(js)?;
    Ok(())
}

fn runtime_bootstrap_script(token: &str) -> String {
    let token_literal = vaeljs_module_policy::js_string_literal(token);
    format!("{}({token_literal})", runtime_bootstrap_source())
}

#[cfg(feature = "npm")]
const REQUIRE_ESM_MAX_FILES: usize = 64;

#[op2]
#[serde]
pub(crate) fn op_npm_cjs_prepare_require_esm(
    state: &mut OpState,
    #[string] token: String,
    #[string] id: String,
) -> CjsOpDto {
    let Some(policy) = policy_for_token(state, &token) else {
        return dto_err("ERR_UNSUPPORTED", "access denied");
    };
    match prepare_require_esm(&policy, &id) {
        Ok(()) => CjsOpDto {
            kind: None,
            id: None,
            dirname: None,
            error: false,
            code: None,
            message: None,
            source: None,
            allowed: true,
            parent_id: None,
        },
        Err(err) => dto_err(err.code, err.message),
    }
}

#[op2]
#[serde]
pub(crate) fn op_npm_cjs_finish_require_esm(
    state: &mut OpState,
    #[string] token: String,
) -> CjsOpDto {
    let Some(policy) = policy_for_token(state, &token) else {
        return dto_err("ERR_UNSUPPORTED", "access denied");
    };
    policy.disarm_require_esm();
    CjsOpDto {
        kind: None,
        id: None,
        dirname: None,
        error: false,
        code: None,
        message: None,
        source: None,
        allowed: true,
        parent_id: None,
    }
}

fn prepare_require_esm(policy: &NpmCjsPolicy, id: &str) -> Result<(), CjsHostError> {
    #[cfg(not(feature = "npm"))]
    {
        let _ = (policy, id);
        Err(CjsHostError {
            code: "ERR_REQUIRE_ESM",
            message: "cannot require() an ECMAScript module: ERR_REQUIRE_ESM".to_owned(),
        })
    }
    #[cfg(feature = "npm")]
    {
        if !id.starts_with("npm://") || !policy.npm_cjs_enabled() {
            return Err(CjsHostError {
                code: "ERR_REQUIRE_ESM",
                message: format!("cannot require() ECMAScript module `{id}`: ERR_REQUIRE_ESM"),
            });
        }
        let Some(npm) = policy.npm.as_ref() else {
            return Err(CjsHostError {
                code: "ERR_UNSUPPORTED",
                message: "npm: CommonJS is not enabled in this build".to_owned(),
            });
        };
        // The root was resolved under require conditions. Keep its full
        // package instance URL, just like each resolved ESM edge below.
        let root = Url::parse(id).map_err(|err| CjsHostError {
            code: "ERR_INVALID_ARG_VALUE",
            message: err.to_string(),
        })?;
        let mut seen = HashSet::new();
        let mut stack = vec![root.clone()];
        while let Some(url) = stack.pop() {
            if !seen.insert(url.clone()) {
                continue;
            }
            if seen.len() > REQUIRE_ESM_MAX_FILES {
                return Err(CjsHostError {
                    code: "ERR_REQUIRE_ESM",
                    message: "require(esm) exceeded the confined module graph cap".to_owned(),
                });
            }
            let current = url.as_str();
            let (file, bytes) = npm.load_classified(&url).map_err(|message| CjsHostError {
                code: "ERR_MODULE_NOT_FOUND",
                message,
            })?;
            policy.require_esm.note(current);
            if !matches!(file.load_kind, NpmLoadKind::Esm(_)) {
                if url == root {
                    return Err(CjsHostError {
                        code: "ERR_REQUIRE_ESM",
                        message: format!("cannot require() `{id}`: ERR_REQUIRE_ESM"),
                    });
                }
                continue;
            }
            let source = String::from_utf8(bytes).map_err(|_| CjsHostError {
                code: "ERR_UNSUPPORTED",
                message: "npm: ECMAScript file is not valid UTF-8".to_owned(),
            })?;
            let scan =
                vaeljs_module_policy::scan_esm_static(current, &source).map_err(|message| {
                    CjsHostError {
                        code: "ERR_REQUIRE_ESM",
                        message,
                    }
                })?;
            if scan.top_level_await {
                return Err(async_require_error(current));
            }
            for edge in scan.edges {
                if let Err(err) = vaeljs_module_policy::import_attr::validate_attributes(
                    edge.attributes
                        .iter()
                        .map(|(key, value)| (key.as_str(), value.as_str())),
                ) {
                    return Err(CjsHostError {
                        code: err.code(),
                        message: err.to_string(),
                    });
                }
                let resolved = npm
                    .resolve_from_npm_referrer(&url, &edge.specifier)
                    .map_err(|message| CjsHostError {
                        code: "ERR_MODULE_NOT_FOUND",
                        message,
                    })?;
                match resolved {
                    crate::npm_loader::NpmReferrerAction::ResolvedUrl(next) => {
                        policy.require_esm.note(next.as_str());
                        stack.push(next);
                    }
                    crate::npm_loader::NpmReferrerAction::DelegateNodeBuiltin(_) => {}
                    crate::npm_loader::NpmReferrerAction::DelegateVaelBuiltin(builtin) => {
                        return Err(CjsHostError {
                            code: "ERR_UNSUPPORTED",
                            message: format!("require(esm) cannot load `{builtin}`"),
                        });
                    }
                }
            }
        }
        policy.arm_require_esm(id);
        Ok(())
    }
}

#[cfg(feature = "npm")]
fn async_require_error(id: &str) -> CjsHostError {
    CjsHostError {
        code: "ERR_REQUIRE_ASYNC_MODULE",
        message: format!(
            "cannot require() ECMAScript module `{id}` because it contains top-level await: ERR_REQUIRE_ASYNC_MODULE"
        ),
    }
}

fn wire_create_require(js: &mut JsRuntime) -> Result<(), String> {
    let runtime = runtime_global(js)?;
    set_named_global(js, RUNTIME_OBJECT_GLOBAL, &runtime)?;
    let patched = js.execute_script(
        "<vaeljs:npm-cjs-create-require>",
        format!(
            r#"(function () {{
  const runtime = globalThis.{RUNTIME_OBJECT_GLOBAL};
  delete globalThis.{RUNTIME_OBJECT_GLOBAL};
  const root = globalThis.{bootstrap};
  if (!root || typeof root.__vaelSetCreateRequire !== "function") {{
    throw new Error("missing node:module hook on bootstrap global");
  }}
  root.__vaelSetCreateRequire(function createRequire(filename) {{
    return runtime.createRequireForParent(filename);
  }});
  return true;
}})()"#,
            bootstrap = crate::node_compat::NODE_BOOTSTRAP_GLOBAL,
        ),
    );
    let _ = remove_named_global(js, RUNTIME_OBJECT_GLOBAL);
    patched.map(|_| ()).map_err(|err| err.to_string())
}

fn register_require_npm_module(js: &mut JsRuntime) -> Result<(), String> {
    let runtime = runtime_global(js)?;
    set_named_global(js, RUNTIME_OBJECT_GLOBAL, &runtime)?;
    let extracted = js.execute_script(
        "<vaeljs:npm-cjs-export>",
        format!(
            "(function () {{ const runtime = globalThis.{RUNTIME_OBJECT_GLOBAL}; delete globalThis.{RUNTIME_OBJECT_GLOBAL}; return runtime.requireNpm; }})()"
        ),
    );
    let require_npm = match extracted {
        Ok(value) => value,
        Err(err) => {
            let _ = remove_named_global(js, RUNTIME_OBJECT_GLOBAL);
            return Err(err.to_string());
        }
    };
    set_named_global(js, RUNTIME_EXPORT_GLOBAL, &require_npm)?;
    let _ = remove_named_global(js, RUNTIME_OBJECT_GLOBAL);
    let registered = crate::runtime::register_native_esm_module(
        js,
        RUNTIME_SPECIFIER,
        runtime_module_source().into(),
    );
    let _ = remove_named_global(js, RUNTIME_EXPORT_GLOBAL);
    registered
}

/// Calls `runLocalCjsFile` on the stored runtime object. Does not publish an op.
pub(crate) fn call_run_local_cjs_file(
    js: &mut JsRuntime,
    id: &str,
    dirname: &str,
) -> Result<(), String> {
    let runtime = runtime_global(js)?;
    set_named_global(js, RUNTIME_OBJECT_GLOBAL, &runtime)?;
    let id = vaeljs_module_policy::js_string_literal(id);
    let dirname = vaeljs_module_policy::js_string_literal(dirname);
    let called = js.execute_script(
        "<vaeljs:run-cjs>",
        format!(
            "(function () {{ const runtime = globalThis.{RUNTIME_OBJECT_GLOBAL}; delete globalThis.{RUNTIME_OBJECT_GLOBAL}; return runtime.runLocalCjsFile({id}, {dirname}); }})()"
        ),
    );
    let _ = remove_named_global(js, RUNTIME_OBJECT_GLOBAL);
    called.map(|_| ()).map_err(|err| err.to_string())
}

fn runtime_global(js: &mut JsRuntime) -> Result<v8::Global<v8::Value>, String> {
    let state = js.op_state();
    let state = state.borrow();
    state
        .try_borrow::<NpmCjsRuntimeHandle>()
        .map(|handle| handle.0.clone())
        .ok_or_else(|| "CommonJS runtime is not installed".to_owned())
}

fn set_named_global(
    js: &mut JsRuntime,
    name: &str,
    value: &v8::Global<v8::Value>,
) -> Result<(), String> {
    let context = js.main_context();
    v8::scope!(let scope, js.v8_isolate());
    let context_local = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context_local);
    let global = scope.get_current_context().global(scope);
    let key = v8::String::new(scope, name)
        .ok_or_else(|| "cannot allocate CommonJS bootstrap key".to_owned())?;
    let local = v8::Local::new(scope, value);
    global
        .set(scope, key.into(), local)
        .ok_or_else(|| "cannot install CommonJS bootstrap binding".to_owned())?;
    Ok(())
}

fn remove_named_global(js: &mut JsRuntime, name: &str) -> Result<(), String> {
    let context = js.main_context();
    v8::scope!(let scope, js.v8_isolate());
    let context_local = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context_local);
    let global = scope.get_current_context().global(scope);
    let key = v8::String::new(scope, name)
        .ok_or_else(|| "cannot allocate CommonJS bootstrap key".to_owned())?;
    global
        .delete(scope, key.into())
        .ok_or_else(|| "cannot remove CommonJS bootstrap binding".to_owned())?;
    Ok(())
}

#[cfg(feature = "npm")]
fn json_module_reason() -> String {
    vaeljs_module_policy::package_module_format(
        std::path::Path::new("module.json"),
        vaeljs_module_policy::PackageType::Unspecified,
    )
    .unwrap_err()
}

/// Why an [`NpmLoadKind::Asset`] file cannot be evaluated as a script.
///
/// `.json` keeps [`ERR_IMPORT_ATTRIBUTE_MISSING`](vaeljs_module_policy::import_attr::ERR_IMPORT_ATTRIBUTE_MISSING).
/// Other assets keep the unsupported-extension reason from
/// [`package_module_format`](vaeljs_module_policy::package_module_format).
#[cfg(feature = "npm")]
fn asset_module_reason(rel_path: &str) -> String {
    vaeljs_module_policy::package_module_format(
        std::path::Path::new(rel_path),
        vaeljs_module_policy::PackageType::Unspecified,
    )
    .err()
    .unwrap_or_else(|| {
        "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED: this file is not an executable module".to_owned()
    })
}

pub(crate) fn store_runtime(state: &mut OpState, runtime: v8::Global<v8::Value>) {
    state.put(NpmCjsRuntimeHandle(runtime));
}

fn new_capability_token() -> Result<String, String> {
    let bytes = vaeljs_std::crypto::envelope::random_bytes(32)
        .map_err(|err| format!("cannot generate CommonJS capability token: {err}"))?;
    if bytes.len() != 32 {
        return Err("CommonJS capability token was not 32 bytes".to_owned());
    }
    let mut out = String::with_capacity(64);
    for byte in &bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

fn token_matches(expected: &str, presented: &str) -> bool {
    let Some(expected_bytes) = decode_hex_32(expected) else {
        return false;
    };
    let presented_bytes = decode_hex_32(presented).unwrap_or([0u8; 32]);
    let mut diff = u8::from(presented.len() != expected.len());
    for index in 0..32 {
        diff |= expected_bytes[index] ^ presented_bytes[index];
    }
    diff == 0
}

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = [0u8; 32];
    for index in 0..32 {
        let hi = hex_nibble(bytes[index * 2])?;
        let lo = hex_nibble(bytes[index * 2 + 1])?;
        out[index] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(all(
    test,
    feature = "npm",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
mod tests {
    use std::collections::HashMap;
    use std::io::Write;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha512};
    use vaeljs_npm::{
        CasStore, CjsDiscoveryBudget, DEFAULT_REGISTRY_ORIGIN, LockedPackage, Lockfile, NpmLimits,
        TarballIngestor,
    };

    use super::*;
    use crate::npm_loader::NpmOptions;
    use crate::{Runtime, RuntimeOptions};

    fn tar_header(name: &str, size: usize) -> [u8; 512] {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        header[..name_bytes.len().min(100)]
            .copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_str = format!("{size:011o}\0");
        header[124..136].copy_from_slice(size_str.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        let csum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(csum.as_bytes());
        header
    }

    fn seed_pkg(cas: &CasStore, files: Vec<(String, String)>) -> (String, String) {
        let mut tar = Vec::new();
        for (rel, content) in files {
            let full = format!("package/{rel}");
            let bytes = content.as_bytes();
            tar.extend_from_slice(&tar_header(&full, bytes.len()));
            tar.extend_from_slice(bytes);
            let pad = (512 - (bytes.len() % 512)) % 512;
            tar.resize(tar.len() + pad, 0);
        }
        tar.resize(tar.len() + 1024, 0);
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar).unwrap();
        let tgz = gz.finish().unwrap();
        let sri = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&tgz)));
        let tree = TarballIngestor::new(cas.clone(), NpmLimits::default())
            .ingest(DEFAULT_REGISTRY_ORIGIN, &sri, &tgz)
            .expect("ingest");
        (sri, tree.tree_sha256)
    }

    fn lock_entry(lock: &mut Lockfile, name: &str, version: &str, sri: &str, tree: &str) {
        lock.specifiers
            .insert(format!("{name}@{version}"), format!("{name}@{version}"));
        lock.packages.insert(
            format!("{name}@{version}"),
            LockedPackage {
                version: version.to_owned(),
                integrity: sri.to_owned(),
                tree_sha256: Some(tree.to_owned()),
                tarball_url: format!("https://registry.npmjs.org/{name}/-/{version}.tgz"),
                dependencies: Default::default(),
            },
        );
    }

    // Run the full runtime path here so the small-cache fixture can stay private.
    #[test]
    fn reexport_discovery_budget_holds_end_to_end_when_package_meta_cache_is_saturated() {
        const SUBDIRS_PER_SATURATOR: usize = 40;
        let project = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let cas = CasStore::new(cache.path());
        let mut lock = Lockfile::new();

        let pad = " ".repeat(1000 * 1024);
        let mut index = String::new();
        let mut files = vec![(
            "package.json".to_owned(),
            r#"{"name":"budget-sat","version":"1.0.0","main":"index.js"}"#.to_owned(),
        )];
        for k in 1..=5 {
            index.push_str(&format!(
                "Object.assign(exports, require(\"./d{k}/mod.js\"));\n"
            ));
            files.push((
                format!("d{k}/package.json"),
                format!(r#"{{"_id":"d{k}","type":"commonjs","_pad":"{pad}"}}"#),
            ));
            files.push((format!("d{k}/mod.js"), format!("exports.fromD{k} = {k};\n")));
        }
        files.push(("index.js".to_owned(), index));
        files.push(("d1/warm.mjs".to_owned(), "export {};\n".to_owned()));
        let (sri, tree) = seed_pkg(&cas, files);
        lock_entry(&mut lock, "budget-sat", "1.0.0", &sri, &tree);

        // Two pure-ESM packages import 80 distinct subdir manifests, more
        // than the test cache can hold.
        for name in ["sat-e2e-a", "sat-e2e-b"] {
            let mut files = vec![(
                "package.json".to_owned(),
                format!(
                    r#"{{"name":"{name}","version":"1.0.0","type":"module","exports":"./entry.mjs"}}"#
                ),
            )];
            let mut entry = String::new();
            for i in 0..SUBDIRS_PER_SATURATOR {
                entry.push_str(&format!("import \"./g{i}/m.mjs\";\n"));
                files.push((
                    format!("g{i}/package.json"),
                    format!(r#"{{"name":"{name}-g{i}","type":"module"}}"#),
                ));
                files.push((format!("g{i}/m.mjs"), "export const x = 1;\n".to_owned()));
            }
            files.push(("entry.mjs".to_owned(), entry));
            let (sri, tree) = seed_pkg(&cas, files);
            lock_entry(&mut lock, name, "1.0.0", &sri, &tree);
        }
        lock.write_atomic(&project.path().join("vael.lock"))
            .unwrap();

        let main = project.path().join("main.mjs");
        std::fs::write(
            &main,
            r#"
// Saturate PackageMetaCache before attempting to prime the d1 manifest.
import "npm:sat-e2e-a@1.0.0";
import "npm:sat-e2e-b@1.0.0";
// If d1 could still enter the cache, discovery would get it for free and
// have room in the byte budget for d5. This must be a miss on a full cache.
await import("npm:budget-sat@1.0.0/d1/warm.mjs");
const mod = await import("npm:budget-sat@1.0.0");
if (mod.fromD1 !== 1 || mod.fromD2 !== 2 || mod.fromD3 !== 3 || mod.fromD4 !== 4) {
  throw new Error("expected first 4 subdirs within discovery metadata budget");
}
if ("fromD5" in mod) {
  throw new Error("expected d5 skipped after discovery metadata budget cap");
}
"#,
        )
        .unwrap();
        Runtime::with_options(
            RuntimeOptions::new()
                .with_npm_cache_dir(cache.path())
                .with_small_package_meta_cache_for_tests(),
        )
        .unwrap()
        .run_file(&main)
        .expect("first 4 subdirs must pass and d5 must be skipped after discovery budget even with cache saturated");
    }

    // Unit test justified by code-ergonomics.md § Testing Cases 1 & 2: observes internal
    // `cas().verified_read_count()` directly on `cjs_reexport_read` after saturating
    // a small `PackageMetaCache`.
    #[test]
    fn cjs_reexport_read_performs_zero_extra_manifest_reads_when_cache_saturated() {
        const SUBDIRS_PER_SATURATOR: usize = 40;
        let project = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let cas = CasStore::new(cache.path());

        let (t_sri, t_tree) = seed_pkg(
            &cas,
            vec![
                (
                    "package.json".to_owned(),
                    r#"{"name":"target-pkg","version":"1.0.0","main":"index.js"}"#.to_owned(),
                ),
                (
                    "index.js".to_owned(),
                    "Object.assign(exports, require('./sub/target.js'));\n".to_owned(),
                ),
                (
                    "sub/package.json".to_owned(),
                    r#"{"name":"target-sub","type":"commonjs"}"#.to_owned(),
                ),
                (
                    "sub/target.js".to_owned(),
                    "exports.fromTarget = 77;\n".to_owned(),
                ),
            ],
        );

        let build_sat_files = |prefix: &str, count: usize| -> Vec<(String, String)> {
            let mut files = Vec::with_capacity(count * 2 + 1);
            files.push((
                "package.json".to_owned(),
                format!(r#"{{"name":"{prefix}","version":"1.0.0","main":"p0/index.js"}}"#),
            ));
            for i in 0..count {
                files.push((
                    format!("p{i}/package.json"),
                    format!(r#"{{"name":"{prefix}-sub-{i}","type":"commonjs"}}"#),
                ));
                files.push((format!("p{i}/index.js"), "exports.x = 1;\n".to_owned()));
            }
            files
        };
        let (a_sri, a_tree) = seed_pkg(&cas, build_sat_files("sat-a", SUBDIRS_PER_SATURATOR));
        let (b_sri, b_tree) = seed_pkg(&cas, build_sat_files("sat-b", SUBDIRS_PER_SATURATOR));

        let mut lock = Lockfile::new();
        lock_entry(&mut lock, "target-pkg", "1.0.0", &t_sri, &t_tree);
        lock_entry(&mut lock, "sat-a", "1.0.0", &a_sri, &a_tree);
        lock_entry(&mut lock, "sat-b", "1.0.0", &b_sri, &b_tree);
        lock.write_atomic(&project.path().join("vael.lock"))
            .unwrap();

        let npm = NpmLoader::new(
            NpmOptions::new()
                .with_cache_dir(cache.path())
                .with_offline(true)
                .with_small_package_meta_cache_for_tests(),
            None,
            None,
            Some(project.path().to_path_buf()),
        );
        let referrer = Url::from_file_path(project.path().join("main.mjs"))
            .unwrap()
            .to_string();
        // Saturate PackageMetaCache (80 distinct subdir package.json entries)
        // BEFORE resolving target-pkg so target-pkg/package.json and
        // target-pkg/sub/package.json cannot enter the cache and remain misses.
        for pkg in ["sat-a", "sat-b"] {
            for i in 0..SUBDIRS_PER_SATURATOR {
                npm.resolve_npm_specifier(&format!("npm:{pkg}@1.0.0/p{i}/index.js"), &referrer)
                    .expect("saturate cache");
            }
        }

        let parent_url = npm
            .resolve_npm_specifier("npm:target-pkg@1.0.0", &referrer)
            .expect("resolve root");

        let budget = CjsDiscoveryBudget::default();
        let resolved_files = RefCell::new(HashMap::new());
        let target = cjs_reexport_resolve(
            &npm,
            &resolved_files,
            parent_url.as_str(),
            "./sub/target.js",
            &budget,
        )
        .expect("resolve reexport");
        assert!(
            budget.used_bytes() > 0,
            "target-pkg/sub/package.json must miss saturated PackageMetaCache and debit budget"
        );

        let reads_before = npm.graph_cas_verified_read_count().expect("graph");
        let source = cjs_reexport_read(&npm, &resolved_files, &target.key)
            .expect("read resolved cjs target");
        let reads_after = npm.graph_cas_verified_read_count().expect("graph");

        assert_eq!(source, "exports.fromTarget = 77;\n");
        assert_eq!(
            reads_after - reads_before,
            1,
            "cjs_reexport_read must perform exactly one verified CAS read (source file only, zero manifest reads)"
        );
        assert!(
            cjs_reexport_read(&npm, &resolved_files, &target.key).is_none(),
            "resolved handle must be consumed on first read"
        );
    }

    /// Sec M3: saturating `confined_cjs_urls` must fail closed — every
    /// later `npm://` referrer is confined, not silently unconfined.
    #[test]
    fn cjs_overflow_fails_closed_for_any_npm_referrer() {
        let scope = RequireEsmScope::new();
        for i in 0..MAX_AUTHORIZED_IDS {
            scope.note_confined_cjs(&format!("npm://pkg@1.0.0/file-{i}.js"));
        }
        assert!(scope.confines_cjs("npm://pkg@1.0.0/file-0.js"));
        assert!(
            !scope.confines_cjs("npm://other@2.0.0/unrecorded.js"),
            "unrecorded npm referrer must be unconfined before overflow"
        );
        // One distinct id past the cap trips the overflow latch.
        scope.note_confined_cjs("npm://other@2.0.0/unrecorded.js");
        assert!(
            scope.confines_cjs("npm://other@2.0.0/unrecorded.js"),
            "overflow must fail closed for any npm:// referrer"
        );
        assert!(
            scope.confines_cjs("npm://never-seen@9.9.9/anything.js"),
            "overflow confines even referrers never noted"
        );
        assert!(
            !scope.confines_cjs("file:///tmp/main.mjs"),
            "overflow must not confine non-npm referrers"
        );
    }
}
