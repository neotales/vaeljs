//! Confined CommonJS host for the QuickJS runtime.
//!
//! Rust resolves and confines. The shared runtime script evaluates once per
//! context and is not installed on `globalThis`.

use std::cell::RefCell;
#[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

#[cfg(feature = "npm")]
use rquickjs::FromJs;
use rquickjs::function::Opt;
use rquickjs::{Ctx, Function, JsLifetime, Object, Persistent, Value};
use vaeljs_node_core::canonical::is_known_bare_node_module;
use vaeljs_node_core::{NPM_CJS_RUNTIME_SOURCE, NPM_CJS_RUNTIME_SPECIFIER};

#[cfg(feature = "npm")]
use vaeljs_module_policy::NpmLoadKind;
#[cfg(feature = "npm")]
use vaeljs_npm::{NpmCjsTarget, NpmResolvedFile};

#[cfg(feature = "npm")]
use crate::npm_loader::NpmLoader;

pub(crate) const RUNTIME_SPECIFIER: &str = NPM_CJS_RUNTIME_SPECIFIER;
/// Backstop bound on remembered authorized ids (NMOD-21).
const MAX_AUTHORIZED_IDS: usize = 16384;

#[cfg(feature = "npm")]
const REQUIRE_ESM_MAX_FILES: usize = 64;

/// Confinement for one `require(esm)` load.
///
/// `active_root` is the one canonical `npm://` URL `Module::import` may
/// short-circuit. The guard clears it when evaluation returns, including on
/// panic. `confined_urls` stays so a later dynamic `import("vael:*")` from a
/// noted module still fails closed. A child `import "npm://other-instance/..."`
/// is not the root and must go through `resolve_from_npm_referrer`.
pub(crate) struct RequireEsmScope {
    confined_urls: RefCell<HashSet<String>>,
    /// Canonical referrer of every CJS module loaded through
    /// `load_source`/`evalFunctionWithFilename`, regardless of extension
    /// (`.js`, `.cjs`, `.CJS`, or extensionless). Loader confinement
    /// is enforced by membership in this set, never by checking the
    /// referrer's filename suffix.
    loaded_cjs: RefCell<HashSet<String>>,
    active_root: RefCell<Option<String>>,
    npm_cjs_loaded: std::cell::Cell<bool>,
}

impl RequireEsmScope {
    fn new() -> Self {
        Self {
            confined_urls: RefCell::new(HashSet::new()),
            loaded_cjs: RefCell::new(HashSet::new()),
            active_root: RefCell::new(None),
            npm_cjs_loaded: std::cell::Cell::new(false),
        }
    }

    pub(crate) fn confines(&self, referrer: &str) -> bool {
        referrer.starts_with("npm://") && self.confined_urls.borrow().contains(referrer)
    }

    /// Record a loaded CJS module's canonical referrer (the id its
    /// wrapper is evaluated under).
    pub(crate) fn note_cjs_module(&self, id: &str) {
        let mut loaded = self.loaded_cjs.borrow_mut();
        loaded.insert(id.to_owned());
        loaded.insert(strip_verbatim_disk_prefix(id).to_owned());
    }

    pub(crate) fn confines_loaded_cjs(&self, referrer: &str) -> bool {
        let loaded = self.loaded_cjs.borrow();
        loaded.contains(referrer) || loaded.contains(strip_verbatim_disk_prefix(referrer))
    }

    #[cfg(feature = "npm")]
    pub(crate) fn note(&self, url: &str) {
        if url.starts_with("npm://") {
            self.confined_urls.borrow_mut().insert(url.to_owned());
        }
    }

    pub(crate) fn note_npm_cjs_loaded(&self) {
        self.npm_cjs_loaded.set(true);
    }

    pub(crate) fn has_confined(&self) -> bool {
        self.npm_cjs_loaded.get()
            || self.active_root.borrow().is_some()
            || !self.confined_urls.borrow().is_empty()
    }

    /// Any CJS module recorded via `note_cjs_module` (including the
    /// `evalFunctionWithFilename` path, which sets no other flag).
    pub(crate) fn has_loaded_cjs(&self) -> bool {
        !self.loaded_cjs.borrow().is_empty()
    }

    /// Consumes and returns true only for the `npm://` URL `require_esm_npm` is importing.
    pub(crate) fn take_import_root(&self, name: &str) -> bool {
        let mut active = self.active_root.borrow_mut();
        if active.as_deref() == Some(name) {
            active.take();
            true
        } else {
            false
        }
    }

    #[cfg(feature = "npm")]
    fn activate(&self, root: &str) -> RequireEsmActiveGuard<'_> {
        *self.active_root.borrow_mut() = Some(root.to_owned());
        RequireEsmActiveGuard { scope: self }
    }
}

/// Clears the active require(esm) root even if evaluation panics.
#[cfg(feature = "npm")]
struct RequireEsmActiveGuard<'a> {
    scope: &'a RequireEsmScope,
}

#[cfg(feature = "npm")]
impl Drop for RequireEsmActiveGuard<'_> {
    fn drop(&mut self) {
        *self.scope.active_root.borrow_mut() = None;
    }
}

pub(crate) struct NpmCjsPolicy {
    #[cfg(feature = "npm")]
    pub(crate) npm: Option<Rc<NpmLoader>>,
    pub(crate) local_root: Option<PathBuf>,
    local_open: RefCell<Option<vaeljs_node_core::cjs_local::LocalCjsRoot>>,
    minted_facades: RefCell<HashSet<String>>,
    authorized: RefCell<HashSet<String>>,
    local_cjs_loaded: std::cell::Cell<bool>,
    blocked_builtins: RefCell<HashSet<String>>,
    pub(crate) require_esm: RequireEsmScope,
}

/// Match cjs_local::path_id without depending on the host OS. Leave UNC paths intact.
fn strip_verbatim_disk_prefix(id: &str) -> &str {
    if let Some(rest) = id.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return rest;
        }
    }
    id
}

impl NpmCjsPolicy {
    pub(crate) fn new(
        #[cfg(feature = "npm")] npm: Option<Rc<NpmLoader>>,
        local_root: Option<PathBuf>,
    ) -> Self {
        Self {
            #[cfg(feature = "npm")]
            npm,
            local_root,
            local_open: RefCell::new(None),
            minted_facades: RefCell::new(HashSet::new()),
            authorized: RefCell::new(HashSet::new()),
            local_cjs_loaded: std::cell::Cell::new(false),
            blocked_builtins: RefCell::new(HashSet::new()),
            require_esm: RequireEsmScope::new(),
        }
    }

    pub(crate) fn set_blocked_builtins(&self, blocked: Vec<String>) {
        *self.blocked_builtins.borrow_mut() = blocked.into_iter().collect();
    }

    pub(crate) fn is_authorized(&self, id: &str) -> bool {
        self.authorized
            .borrow()
            .contains(strip_verbatim_disk_prefix(id))
    }

    pub(crate) fn has_local_cjs_loaded(&self) -> bool {
        self.local_cjs_loaded.get()
    }

    #[cfg(test)]
    pub(crate) fn set_local_cjs_loaded_for_test(&self) {
        self.local_cjs_loaded.set(true);
    }

    #[cfg(test)]
    pub(crate) fn authorize_for_test(&self, id: &str) {
        self.authorize(id);
    }

    #[cfg(feature = "npm")]
    pub(crate) fn mint_facade(&self, url: &str) {
        if url.starts_with("npm://") {
            self.minted_facades.borrow_mut().insert(url.to_owned());
        }
    }

    pub(crate) fn authorize(&self, id: &str) {
        let mut authorized = self.authorized.borrow_mut();
        let key = strip_verbatim_disk_prefix(id).to_owned();
        if authorized.contains(&key) {
            return;
        }
        // Backstop bound (NMOD-21); see the V8 policy for rationale.
        if authorized.len() >= MAX_AUTHORIZED_IDS {
            authorized.clear();
        }
        authorized.insert(key);
    }

    /// Removes one authorized id (JS `require.cache` eviction, NMOD-21).
    pub(crate) fn evict_authorized(&self, id: &str) {
        self.authorized
            .borrow_mut()
            .remove(strip_verbatim_disk_prefix(id));
    }

    fn load_allowed(&self, id: &str) -> bool {
        self.minted_facades.borrow().contains(id) || self.is_authorized(id)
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

    pub(crate) fn facade_allowed(&self, url: &str) -> bool {
        url.starts_with("npm://")
            && self.npm_cjs_enabled()
            && self.minted_facades.borrow().contains(url)
    }

    fn local_root(
        &self,
    ) -> Result<Option<vaeljs_node_core::cjs_local::LocalCjsRoot>, (&'static str, String)> {
        let Some(path) = &self.local_root else {
            return Ok(None);
        };
        if let Some(open) = self.local_open.borrow().clone() {
            return Ok(Some(open));
        }
        let open = vaeljs_node_core::cjs_local::LocalCjsRoot::open(path)
            .map_err(|err| (err.code, err.message))?;
        *self.local_open.borrow_mut() = Some(open.clone());
        Ok(Some(open))
    }
}

pub(crate) struct NpmCjsRuntime {
    pub(crate) object: Persistent<Object<'static>>,
    pub(crate) policy: Rc<NpmCjsPolicy>,
}

unsafe impl<'js> JsLifetime<'js> for NpmCjsRuntime {
    type Changed<'to> = NpmCjsRuntime;
}

struct HostError {
    code: &'static str,
    message: String,
}

fn shipped(specifier: &str) -> bool {
    crate::node_compat::resolve_specifier(specifier).is_some()
}

fn unsupported_builtin(id: &str) -> HostError {
    HostError {
        code: "ERR_UNSUPPORTED",
        message: format!(
            "cannot require() `{id}`: Node.js built-in modules are not implemented for this specifier"
        ),
    }
}

pub(crate) fn resolve_to_object<'js>(
    ctx: &Ctx<'js>,
    policy: &NpmCjsPolicy,
    parent: &str,
    specifier: &str,
) -> rquickjs::Result<Object<'js>> {
    match resolve_host(policy, parent, specifier) {
        Ok(resolved) => {
            let obj = Object::new(ctx.clone())?;
            // Host-produced records must not dispatch guest-installed setters
            // when their fields are populated through QuickJS's `set` API.
            obj.set_prototype(None)?;
            obj.set("kind", resolved.kind)?;
            obj.set("id", resolved.id)?;
            if let Some(dirname) = resolved.dirname {
                obj.set("dirname", dirname)?;
            }
            Ok(obj)
        }
        Err(err) => Err(throw_coded(ctx, err.code, &err.message)),
    }
}

struct Resolved {
    kind: String,
    id: String,
    dirname: Option<String>,
}

fn resolve_host(
    policy: &NpmCjsPolicy,
    parent: &str,
    specifier: &str,
) -> Result<Resolved, HostError> {
    if parent.starts_with("npm://") {
        #[cfg(not(feature = "npm"))]
        {
            let _ = (policy, specifier);
            return Err(HostError {
                code: "ERR_UNSUPPORTED",
                message: "npm: CommonJS is not enabled in this build".to_owned(),
            });
        }
        #[cfg(feature = "npm")]
        {
            let Some(npm) = &policy.npm else {
                return Err(HostError {
                    code: "ERR_UNSUPPORTED",
                    message: "npm: CommonJS is not enabled in this build".to_owned(),
                });
            };
            if !npm.npm_cjs() {
                return Err(HostError {
                    code: "ERR_UNSUPPORTED",
                    message: "npm: CommonJS is disabled (--no-npm-cjs)".to_owned(),
                });
            }
            let parent_url = url::Url::parse(parent).map_err(|err| HostError {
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
                NpmCjsTarget::NodeBuiltin(id) => builtin_resolved(policy, id),
                NpmCjsTarget::File(file) => {
                    policy.authorize(file.url.as_str());
                    file_resolved(file)
                }
            };
        }
    }
    let Some(root) = policy
        .local_root()
        .map_err(|(code, message)| HostError { code, message })?
    else {
        return Err(HostError {
            code: "ERR_UNSUPPORTED",
            message: "local CommonJS is not enabled".to_owned(),
        });
    };
    let target = root
        .resolve(parent, specifier, is_known_bare_node_module)
        .map_err(|err| HostError {
            code: err.code,
            message: err.message,
        })?;
    match target {
        vaeljs_node_core::cjs_local::LocalCjsTarget::NodeBuiltin(id) => {
            builtin_resolved(policy, id)
        }
        vaeljs_node_core::cjs_local::LocalCjsTarget::File { id, dirname, kind } => {
            policy.authorize(&id);
            Ok(Resolved {
                kind: match kind {
                    vaeljs_node_core::cjs_local::LocalCjsKind::Json => "json".to_owned(),
                    vaeljs_node_core::cjs_local::LocalCjsKind::Cjs => "cjs".to_owned(),
                    vaeljs_node_core::cjs_local::LocalCjsKind::Native => "native".to_owned(),
                },
                id,
                dirname: Some(dirname),
            })
        }
    }
}

fn builtin_resolved(policy: &NpmCjsPolicy, id: String) -> Result<Resolved, HostError> {
    if let Some(canonical) = crate::node_compat::resolve_specifier(&id) {
        if vaeljs_module_policy::is_builtin_blocked(
            canonical,
            policy.blocked_builtins.borrow().iter().map(String::as_str),
        ) {
            return Err(HostError {
                code: "ERR_ACCESS_DENIED",
                message: format!("cannot require() `{id}`: built-in module is disabled"),
            });
        }
        Ok(Resolved {
            kind: "builtin".to_owned(),
            id,
            dirname: None,
        })
    } else if shipped(&id) {
        Ok(Resolved {
            kind: "builtin".to_owned(),
            id,
            dirname: None,
        })
    } else {
        Err(unsupported_builtin(&id))
    }
}

#[cfg(feature = "npm")]
fn file_resolved(file: NpmResolvedFile) -> Result<Resolved, HostError> {
    let kind = match file.load_kind {
        NpmLoadKind::Json => "json",
        NpmLoadKind::CommonJs => "cjs",
        NpmLoadKind::Asset => {
            return Err(HostError {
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
    Ok(Resolved {
        kind: kind.to_owned(),
        id: file.url.to_string(),
        dirname: Some(npm_dirname(file.url.as_str())),
    })
}

#[cfg(feature = "npm")]
fn map_resolver_error(err: vaeljs_npm::ResolverError) -> HostError {
    let code = match &err {
        vaeljs_npm::ResolverError::DisallowedImport { .. } => "ERR_UNSUPPORTED",
        vaeljs_npm::ResolverError::Exports(inner) => match inner {
            vaeljs_npm::ExportsError::RequireEsm { .. } => "ERR_REQUIRE_ESM",
            vaeljs_npm::ExportsError::ExcludedNativeBinary { .. } => "ERR_UNSUPPORTED",
            _ => "ERR_MODULE_NOT_FOUND",
        },
        _ => "ERR_MODULE_NOT_FOUND",
    };
    HostError {
        code,
        message: err.to_string(),
    }
}

fn load_source(policy: &NpmCjsPolicy, id: &str) -> Result<String, HostError> {
    if id.starts_with("npm://") && !policy.npm_cjs_enabled() {
        return Err(HostError {
            code: "ERR_UNSUPPORTED",
            message: "npm: CommonJS is disabled (--no-npm-cjs)".to_owned(),
        });
    }
    if !policy.load_allowed(id) {
        return Err(HostError {
            code: "ERR_UNSUPPORTED",
            message: "access denied".to_owned(),
        });
    }
    if id.starts_with("npm://") {
        #[cfg(not(feature = "npm"))]
        {
            let _ = policy;
            return Err(HostError {
                code: "ERR_UNSUPPORTED",
                message: "npm: CommonJS is not enabled in this build".to_owned(),
            });
        }
        #[cfg(feature = "npm")]
        {
            let Some(npm) = &policy.npm else {
                return Err(HostError {
                    code: "ERR_UNSUPPORTED",
                    message: "npm: CommonJS is not enabled in this build".to_owned(),
                });
            };
            let url = url::Url::parse(id).map_err(|err| HostError {
                code: "ERR_INVALID_ARG_VALUE",
                message: err.to_string(),
            })?;
            let (_file, bytes) = npm.load_classified(&url).map_err(|message| HostError {
                code: "ERR_MODULE_NOT_FOUND",
                message,
            })?;
            policy.require_esm.note_npm_cjs_loaded();
            policy.require_esm.note_cjs_module(id);
            return String::from_utf8(bytes).map_err(|_| HostError {
                code: "ERR_UNSUPPORTED",
                message: "npm: CommonJS file is not valid UTF-8".to_owned(),
            });
        }
    }
    let Some(root) = policy
        .local_root()
        .map_err(|(code, message)| HostError { code, message })?
    else {
        return Err(HostError {
            code: "ERR_UNSUPPORTED",
            message: "local CommonJS is not enabled".to_owned(),
        });
    };
    let source = root.read_source(id).map_err(|err| HostError {
        code: err.code,
        message: err.message,
    })?;
    policy.local_cjs_loaded.set(true);
    policy.require_esm.note_cjs_module(id);
    Ok(source)
}

fn allow_facade_object<'js>(
    ctx: &Ctx<'js>,
    policy: &NpmCjsPolicy,
    url: &str,
) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    let allowed = policy.facade_allowed(url);
    if allowed {
        policy.require_esm.note_npm_cjs_loaded();
    }
    obj.set("allowed", allowed)?;
    if allowed {
        obj.set("dirname", npm_dirname(url))?;
    }
    Ok(obj)
}

pub(crate) fn can_create<'js>(
    ctx: &Ctx<'js>,
    policy: &NpmCjsPolicy,
    filename: &str,
    caller: Option<&str>,
) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    #[cfg(feature = "npm")]
    if filename == "/"
        && caller.is_some_and(|caller| npm_caller_owns_file(policy, caller, Some(caller)))
    {
        obj.set("allowed", true)?;
        obj.set("parentId", "/")?;
        obj.set("dirname", "/")?;
        return Ok(obj);
    }
    let owned = match vaeljs_node_core::url::confined_npm_filename(filename) {
        Ok(Some(owned)) => owned,
        // Not npm input at all: keep the raw text for the local-root check.
        Ok(None) => filename.to_owned(),
        // Looks like npm input but is malformed: fail closed rather than
        // re-parsing the raw text as a local path or URL.
        Err(_) => {
            obj.set("allowed", false)?;
            return Ok(obj);
        }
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
        obj.set("allowed", allowed)?;
        if allowed {
            obj.set("parentId", filename)?;
            obj.set("dirname", npm_dirname(filename))?;
        }
        return Ok(obj);
    }
    let Ok(Some(root)) = policy.local_root() else {
        obj.set("allowed", false)?;
        return Ok(obj);
    };
    if !root.caller_may_create_local(caller) {
        obj.set("allowed", false)?;
        return Ok(obj);
    }
    match root.gate(filename) {
        Ok(Some((id, dirname))) => {
            policy.authorize(&id);
            obj.set("allowed", true)?;
            obj.set("parentId", id)?;
            obj.set("dirname", dirname)?;
        }
        _ => obj.set("allowed", false)?,
    }
    Ok(obj)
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
    let Ok(filename_url) = url::Url::parse(filename) else {
        return false;
    };
    let Ok(caller_url) = url::Url::parse(caller) else {
        return false;
    };
    npm.caller_owns_instance_file(&caller_url, &filename_url)
}

fn npm_dirname(url: &str) -> String {
    match url.rfind('/') {
        Some(index) if index > 0 => url[..index].to_owned(),
        _ => url.to_owned(),
    }
}

pub(crate) fn runtime_referrer_allowed(referrer: &str) -> bool {
    referrer.starts_with("npm://")
}

pub(crate) fn instantiate<'js>(
    ctx: &Ctx<'js>,
    policy: Rc<NpmCjsPolicy>,
    get_builtin: Function<'js>,
) -> rquickjs::Result<Object<'js>> {
    let host = Object::new(ctx.clone())?;
    let policy_resolve = Rc::clone(&policy);
    host.set(
        "resolveCjs",
        Function::new(
            ctx.clone(),
            move |ctx, parent: String, specifier: String| {
                resolve_to_object(&ctx, &policy_resolve, &parent, &specifier)
            },
        )?,
    )?;
    let policy_load = Rc::clone(&policy);
    host.set(
        "loadCjsSource",
        Function::new(ctx.clone(), move |ctx, id: String| {
            load_source(&policy_load, &id).map_err(|err| throw_coded(&ctx, err.code, &err.message))
        })?,
    )?;
    // Compile CJS wrappers under their module filename so dynamic
    // import() inside a CJS module resolves with the module as referrer
    // instead of QuickJS's `<input>` (NVM-06). Absent on V8, where the
    // shared runtime falls back to the Function constructor.
    let policy_eval_fn = Rc::clone(&policy);
    host.set(
        "evalFunctionWithFilename",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, params: rquickjs::Array<'js>, body: String, filename: String| {
                if body.len() > 17 * 1024 * 1024 || filename.len() > 4096 || params.len() > 64 {
                    return Err(throw_coded(
                        &ctx,
                        "ERR_OUT_OF_RANGE",
                        "CJS wrapper source or filename exceeds its limit",
                    ));
                }
                let mut param_names: Vec<String> = Vec::with_capacity(params.len());
                for index in 0..params.len() {
                    let param: String = params.get(index)?;
                    // Internal wrapper parameters are fixed literals
                    // from the JS runtime; refuse anything that could
                    // splice out of the parameter list.
                    if param.is_empty()
                        || !param
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
                    {
                        return Err(throw_coded(
                            &ctx,
                            "ERR_INVALID_ARG_VALUE",
                            "CJS wrapper parameter is not a simple identifier",
                        ));
                    }
                    param_names.push(param);
                }
                let filename_c = std::ffi::CString::new(filename.clone()).map_err(|_| {
                    throw_coded(
                        &ctx,
                        "ERR_INVALID_ARG_VALUE",
                        "CJS module filename contains a NUL byte",
                    )
                })?;
                // Compile-only outer-bytecode proof (see
                // `eval_function_with_filename` in node_vm.rs): the
                // wrapped script is never executed unless its outer
                // bytecode is byte-for-byte the clean empty template,
                // so a body that closes the wrapper and continues at
                // script level throws SyntaxError with zero executed
                // code. There is deliberately no unvalidated
                // eval-under-filename binding beside this one.
                policy_eval_fn.require_esm.note_cjs_module(&filename);
                crate::node_vm::eval_function_with_filename(
                    &ctx,
                    &param_names,
                    body.as_bytes(),
                    &filename_c,
                )
            },
        )?,
    )?;
    let policy_evict = Rc::clone(&policy);
    host.set(
        "evictAuthorized",
        Function::new(ctx.clone(), move |id: String| {
            policy_evict.evict_authorized(&id);
        })?,
    )?;
    // `Module._cache` gate (C4): same native caller extraction as
    // `canCreateRequire` below, then the local-root provenance check.
    let policy_trusted = Rc::clone(&policy);
    host.set(
        "isTrustedLocalCaller",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, stack: Opt<String>| -> rquickjs::Result<bool> {
                use vaeljs_node_core::cjs_caller;
                if crate::node_vm::foreign_context(&ctx) {
                    return Ok(false);
                }
                let text_trusted = stack
                    .0
                    .as_deref()
                    .and_then(cjs_caller::first_external_caller)
                    .is_some_and(|name| !cjs_caller::is_untrusted_frame(&name));
                if !text_trusted {
                    return Ok(false);
                }
                let native = (0..128)
                    .filter_map(|level| ctx.script_or_module_name(level))
                    .map(|atom| atom.to_string().ok())
                    .find(|name| {
                        name.as_deref()
                            .is_none_or(|name| !cjs_caller::is_internal_caller_frame(name))
                    })
                    .flatten();
                let caller = cjs_caller::public_caller(native);
                let trusted = matches!(policy_trusted.local_root(), Ok(Some(root))
                    if root.caller_may_create_local(Some(&caller)));
                Ok(trusted)
            },
        )?,
    )?;
    let policy_facade = Rc::clone(&policy);
    host.set(
        "npmFilePath",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, id: String| {
            vaeljs_node_core::url::npm_url_to_virtual_path(&id)
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(|err| throw_coded(&ctx, "ERR_INVALID_URL", &err.to_string()))
        })?,
    )?;
    host.set(
        "allowFacade",
        Function::new(ctx.clone(), move |ctx, url: String| {
            allow_facade_object(&ctx, &policy_facade, &url)
        })?,
    )?;
    let policy_esm = Rc::clone(&policy);
    host.set(
        "requireEsm",
        Function::new(ctx.clone(), move |ctx, id: String| {
            require_esm_value(&ctx, &policy_esm, &id)
                .map_err(|err| throw_coded(&ctx, err.code, &err.message))
        })?,
    )?;
    host.set(
        "canCreateRequire",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, filename: String, stack: Opt<String>| {
                use vaeljs_node_core::cjs_caller;
                // Native bytecode metadata supplies the identity. The
                // boot-captured text can only veto it, e.g. when the trace is
                // truncated before the first caller or records an unknown frame.
                let native = if !crate::node_vm::foreign_context(&ctx)
                    && stack
                        .0
                        .as_deref()
                        .and_then(cjs_caller::first_external_caller)
                        .is_some_and(|name| !cjs_caller::is_untrusted_frame(&name))
                {
                    (0..128)
                        .filter_map(|level| ctx.script_or_module_name(level))
                        .map(|atom| atom.to_string().ok())
                        .find(|name| {
                            name.as_deref()
                                .is_none_or(|name| !cjs_caller::is_internal_caller_frame(name))
                        })
                        .flatten()
                } else {
                    None
                };
                let caller = cjs_caller::public_caller(native);
                can_create(&ctx, &policy, &filename, Some(&caller))
            },
        )?,
    )?;
    let factory_src = format!("({})", NPM_CJS_RUNTIME_SOURCE);
    // rquickjs names this eval `eval_script`. That name is an internal frame.
    let factory: Function = ctx.eval(factory_src)?;
    factory.call((host, get_builtin))
}

fn require_esm_value<'js>(
    ctx: &Ctx<'js>,
    policy: &NpmCjsPolicy,
    id: &str,
) -> Result<Value<'js>, HostError> {
    #[cfg(not(feature = "npm"))]
    {
        let _ = (ctx, policy, id);
        Err(HostError {
            code: "ERR_REQUIRE_ESM",
            message: "cannot require() an ECMAScript module: ERR_REQUIRE_ESM".to_owned(),
        })
    }
    #[cfg(feature = "npm")]
    {
        require_esm_npm(ctx, policy, id)
    }
}

#[cfg(feature = "npm")]
fn require_esm_npm<'js>(
    ctx: &Ctx<'js>,
    policy: &NpmCjsPolicy,
    id: &str,
) -> Result<Value<'js>, HostError> {
    if !id.starts_with("npm://") || !policy.npm_cjs_enabled() {
        return Err(HostError {
            code: "ERR_REQUIRE_ESM",
            message: format!("cannot require() ECMAScript module `{id}`: ERR_REQUIRE_ESM"),
        });
    }
    let Some(npm) = &policy.npm else {
        return Err(HostError {
            code: "ERR_UNSUPPORTED",
            message: "npm: CommonJS is not enabled in this build".to_owned(),
        });
    };
    prepare_require_esm_graph(policy, npm, id)?;
    let guard = policy.require_esm.activate(id);
    // `Module::import` resolves through the runtime loader. An already loaded
    // `npm://` name is the module a static `import` evaluated, so side effects
    // run once and the namespace object is the same one.
    let promise_result = rquickjs::Module::import(ctx, id);
    drop(guard);
    let promise = promise_result.map_err(|err| HostError {
        code: "ERR_REQUIRE_ESM",
        message: format!("cannot require() ECMAScript module `{id}`: {err}"),
    })?;
    match promise.finish::<Object>() {
        Ok(namespace) => Ok(namespace.into()),
        Err(rquickjs::Error::WouldBlock) => Err(async_module_error(id)),
        Err(err) => Err(host_error_from_catch(ctx, id, &err)),
    }
}

#[cfg(feature = "npm")]
fn prepare_require_esm_graph(
    policy: &NpmCjsPolicy,
    npm: &NpmLoader,
    id: &str,
) -> Result<(), HostError> {
    // The root was resolved under require conditions. Keep its full package
    // instance URL, just like URLs resolved from each ESM referrer below.
    let root = url::Url::parse(id).map_err(|err| HostError {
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
            return Err(HostError {
                code: "ERR_REQUIRE_ESM",
                message: "require(esm) exceeded the confined module graph cap".to_owned(),
            });
        }
        let current = url.as_str();
        let (file, bytes) = npm.load_classified(&url).map_err(|message| HostError {
            code: "ERR_MODULE_NOT_FOUND",
            message,
        })?;
        policy.require_esm.note(current);
        if !matches!(file.load_kind, NpmLoadKind::Esm(_)) {
            if url == root {
                return Err(HostError {
                    code: "ERR_REQUIRE_ESM",
                    message: format!("cannot require() `{id}`: ERR_REQUIRE_ESM"),
                });
            }
            continue;
        }
        let source = String::from_utf8(bytes).map_err(|_| HostError {
            code: "ERR_UNSUPPORTED",
            message: "npm: ECMAScript file is not valid UTF-8".to_owned(),
        })?;
        let scan = vaeljs_module_policy::scan_esm_static(current, &source).map_err(|message| {
            HostError {
                code: "ERR_REQUIRE_ESM",
                message,
            }
        })?;
        if scan.top_level_await {
            return Err(async_module_error(current));
        }
        for edge in scan.edges {
            if let Err(err) = vaeljs_module_policy::import_attr::validate_attributes(
                edge.attributes
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str())),
            ) {
                return Err(HostError {
                    code: err.code(),
                    message: err.to_string(),
                });
            }
            let resolved = npm
                .resolve_from_npm_referrer(&url, &edge.specifier)
                .map_err(|message| HostError {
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
                    return Err(HostError {
                        code: "ERR_UNSUPPORTED",
                        message: format!("require(esm) cannot load `{builtin}`"),
                    });
                }
            }
        }
    }
    Ok(())
}

#[cfg(feature = "npm")]
fn async_module_error(id: &str) -> HostError {
    HostError {
        code: "ERR_REQUIRE_ASYNC_MODULE",
        message: format!(
            "cannot require() ECMAScript module `{id}` because it contains top-level await: ERR_REQUIRE_ASYNC_MODULE"
        ),
    }
}

#[cfg(feature = "npm")]
fn host_error_from_catch(ctx: &Ctx<'_>, id: &str, err: &rquickjs::Error) -> HostError {
    let caught = ctx.catch();
    let (code, detail) = if let Ok(object) = Object::from_js(ctx, caught) {
        let code = object.get::<_, String>("code").ok();
        let message = object.get::<_, String>("message").unwrap_or_default();
        (code, message)
    } else {
        (None, String::new())
    };
    let detail = if detail.is_empty() {
        err.to_string()
    } else {
        detail
    };
    let code = match code.as_deref() {
        Some("ERR_REQUIRE_CYCLE") => "ERR_REQUIRE_CYCLE",
        Some("ERR_REQUIRE_ASYNC_MODULE") => "ERR_REQUIRE_ASYNC_MODULE",
        Some("ERR_UNSUPPORTED") => "ERR_UNSUPPORTED",
        Some("ERR_IMPORT_ATTRIBUTE_UNSUPPORTED") => "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED",
        Some("ERR_IMPORT_ATTRIBUTE_MISSING") => "ERR_IMPORT_ATTRIBUTE_MISSING",
        Some("ERR_MODULE_NOT_FOUND") => "ERR_MODULE_NOT_FOUND",
        _ if detail.contains("ERR_REQUIRE_ASYNC_MODULE") || detail.contains("top-level await") => {
            "ERR_REQUIRE_ASYNC_MODULE"
        }
        _ => "ERR_REQUIRE_ESM",
    };
    HostError {
        code,
        message: format!("cannot require() ECMAScript module `{id}`: {detail}"),
    }
}

/// Throws an intrinsic `Error` carrying `code` as an own data property.
///
/// The error and its `code` are created through native QuickJS calls only: no
/// guest script runs, no global is looked up, and the property is defined with
/// `[[DefineOwnProperty]]` so a poisoned `Object.prototype` getter/setter or a
/// replaced `Object.defineProperty` cannot observe or intercept the throw.
pub(crate) fn throw_coded<'js>(ctx: &Ctx<'js>, code: &str, message: &str) -> rquickjs::Error {
    let err = match rquickjs::Exception::from_message(ctx.clone(), message) {
        Ok(err) => err,
        Err(err) => return err,
    };
    let object = err.into_object();
    match object.prop(
        "code",
        rquickjs::object::Property::from(code)
            .writable()
            .enumerable()
            .configurable(),
    ) {
        Ok(()) => ctx.throw(object.into_value()),
        Err(_) => rquickjs::Error::Exception,
    }
}

#[cfg(feature = "npm")]
pub(crate) enum NpmBytes {
    JavaScript(Vec<u8>),
    TypeScript(Vec<u8>),
    Facade(String),
}

#[cfg(feature = "npm")]
pub(crate) struct CjsReexportFollow<'a> {
    pub(crate) resolve:
        &'a mut dyn FnMut(&str, &str) -> Option<vaeljs_module_policy::CjsReexportTarget>,
    pub(crate) read: &'a mut dyn FnMut(&str) -> Option<String>,
}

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
            Ok(NpmBytes::Facade(vaeljs_module_policy::render_cjs_facade(
                url,
                &named_exports(url, &source, follow),
            )))
        }
    }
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
    let parent_url = url::Url::parse(parent).ok()?;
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

pub(crate) struct CjsRuntimeModule;

impl rquickjs::module::ModuleDef for CjsRuntimeModule {
    fn declare(declare: &rquickjs::module::Declarations) -> rquickjs::Result<()> {
        declare.declare("requireNpm")?;
        Ok(())
    }

    fn evaluate<'js>(
        ctx: &Ctx<'js>,
        exports: &rquickjs::module::Exports<'js>,
    ) -> rquickjs::Result<()> {
        let state = ctx
            .userdata::<NpmCjsRuntime>()
            .ok_or(rquickjs::Error::Unknown)?;
        let runtime = state.object.clone().restore(ctx)?;
        let value: Value = runtime.get("requireNpm")?;
        exports.export("requireNpm", value)?;
        Ok(())
    }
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
        let referrer = url::Url::from_file_path(project.path().join("main.mjs"))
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
}
