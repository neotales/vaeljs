//! Confined CommonJS host for the QuickJS runtime.
//!
//! Rust resolves and confines. The shared runtime script evaluates once per
//! context and is not installed on `globalThis`.

use std::cell::RefCell;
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
    active_root: RefCell<Option<String>>,
    npm_cjs_loaded: std::cell::Cell<bool>,
}

impl RequireEsmScope {
    fn new() -> Self {
        Self {
            confined_urls: RefCell::new(HashSet::new()),
            active_root: RefCell::new(None),
            npm_cjs_loaded: std::cell::Cell::new(false),
        }
    }

    pub(crate) fn confines(&self, referrer: &str) -> bool {
        referrer.starts_with("npm://") && self.confined_urls.borrow().contains(referrer)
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
        self.authorized.borrow().contains(id)
    }

    pub(crate) fn has_local_cjs_loaded(&self) -> bool {
        self.local_cjs_loaded.get()
    }

    #[cfg(test)]
    pub(crate) fn set_local_cjs_loaded_for_test(&self) {
        self.local_cjs_loaded.set(true);
    }

    #[cfg(feature = "npm")]
    pub(crate) fn mint_facade(&self, url: &str) {
        if url.starts_with("npm://") {
            self.minted_facades.borrow_mut().insert(url.to_owned());
        }
    }

    fn authorize(&self, id: &str) {
        self.authorized.borrow_mut().insert(id.to_owned());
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
                Err(vaeljs_npm::ResolverError::Exports(vaeljs_npm::ExportsError::RequireEsm {
                    path,
                    ..
                })) => {
                    return esm_require_resolved(policy, parent, &path);
                }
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
                },
                id,
                dirname: Some(dirname),
            })
        }
    }
}

fn builtin_resolved(policy: &NpmCjsPolicy, id: String) -> Result<Resolved, HostError> {
    if let Some(canonical) = crate::node_compat::resolve_specifier(&id) {
        if policy.blocked_builtins.borrow().contains(canonical) {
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
fn esm_require_resolved(
    policy: &NpmCjsPolicy,
    parent: &str,
    rel_path: &str,
) -> Result<Resolved, HostError> {
    let parent_url = url::Url::parse(parent).map_err(|err| HostError {
        code: "ERR_INVALID_ARG_VALUE",
        message: err.to_string(),
    })?;
    let mut parsed =
        vaeljs_npm::specifier::parse_virtual_url(&parent_url).map_err(|err| HostError {
            code: "ERR_INVALID_ARG_VALUE",
            message: err.to_string(),
        })?;
    parsed.rel_path = rel_path.to_owned();
    let target = parsed.to_url().map_err(|err| HostError {
        code: "ERR_INVALID_ARG_VALUE",
        message: err.to_string(),
    })?;
    policy.authorize(target.as_str());
    Ok(Resolved {
        kind: "esm".to_owned(),
        id: target.to_string(),
        dirname: Some(npm_dirname(target.as_str())),
    })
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
        NpmLoadKind::Esm(_) => {
            return Err(HostError {
                code: "ERR_REQUIRE_ESM",
                message: format!(
                    "cannot require() ECMAScript module `{}`: ERR_REQUIRE_ESM",
                    file.url
                ),
            });
        }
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
    let owned = vaeljs_node_core::url::confined_npm_filename(filename);
    let filename = owned.as_deref().unwrap_or(filename);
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
    let policy_facade = Rc::clone(&policy);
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
            move |ctx, filename: String, stack: Opt<String>| {
                // The stack string is produced by the boot-captured intrinsic
                // getter. The runtime returns no string while
                // Error.prepareStackTrace or a short stackTraceLimit is
                // installed. `<input>` / `<eval>` / unknown frames stop here
                // and are not skipped to an outer ESM caller.
                let caller = stack
                    .0
                    .as_deref()
                    .and_then(vaeljs_node_core::cjs_caller::first_external_caller);
                can_create(&ctx, &policy, &filename, caller.as_deref())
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
    let mut seen = HashSet::new();
    let mut stack = vec![id.to_owned()];
    while let Some(current) = stack.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        if seen.len() > REQUIRE_ESM_MAX_FILES {
            return Err(HostError {
                code: "ERR_REQUIRE_ESM",
                message: "require(esm) exceeded the confined module graph cap".to_owned(),
            });
        }
        let url = url::Url::parse(&current).map_err(|err| HostError {
            code: "ERR_INVALID_ARG_VALUE",
            message: err.to_string(),
        })?;
        let (file, bytes) = npm.load_classified(&url).map_err(|message| HostError {
            code: "ERR_MODULE_NOT_FOUND",
            message,
        })?;
        policy.require_esm.note(&current);
        if !matches!(file.load_kind, NpmLoadKind::Esm(_)) {
            if current == id {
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
        let scan = vaeljs_module_policy::scan_esm_static(&current, &source).map_err(|message| {
            HostError {
                code: "ERR_REQUIRE_ESM",
                message,
            }
        })?;
        if scan.top_level_await {
            return Err(async_module_error(&current));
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
                    stack.push(next.to_string());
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

pub(crate) fn throw_coded<'js>(ctx: &Ctx<'js>, code: &str, message: &str) -> rquickjs::Error {
    let script = format!(
        "(function(code, message) {{ const err = new Error(message); err.code = code; throw err; }})({}, {})",
        vaeljs_module_policy::js_string_literal(code),
        vaeljs_module_policy::js_string_literal(message),
    );
    match ctx.eval::<Value, _>(script) {
        Err(err) => err,
        Ok(_) => rquickjs::Error::Exception,
    }
}

#[cfg(feature = "npm")]
pub(crate) enum NpmBytes {
    JavaScript(Vec<u8>),
    TypeScript(Vec<u8>),
    Facade(String),
}

#[cfg(feature = "npm")]
type CjsReexportFollow<'a> = &'a mut dyn FnMut(&str, &str) -> Option<(String, String)>;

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

/// Loads one relative CJS re-export inside the same package, or `None` on a miss.
#[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
pub(crate) fn cjs_reexport_child(
    npm: &crate::npm_loader::NpmLoader,
    parent: &str,
    spec: &str,
) -> Option<(String, String)> {
    if !(spec.starts_with("./") || spec.starts_with("../")) {
        return None;
    }
    let parent_url = url::Url::parse(parent).ok()?;
    let target = npm
        .resolve_cjs_specifier(&parent_url, spec, |_| false)
        .ok()?;
    let NpmCjsTarget::File(file) = target else {
        return None;
    };
    if !matches!(file.load_kind, NpmLoadKind::CommonJs) {
        return None;
    }
    let (_loaded, bytes) = npm.load_classified(&file.url).ok()?;
    let source = String::from_utf8(bytes).ok()?;
    Some((file.url.to_string(), source))
}

#[cfg(all(feature = "npm", feature = "cjs-exports"))]
fn named_exports(url: &str, source: &str, follow: CjsReexportFollow<'_>) -> Vec<String> {
    vaeljs_module_policy::named_exports_following(url, source, follow)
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
