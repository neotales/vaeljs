//! Confined CommonJS host for the V8 runtime.
//!
//! Rust resolves and confines. The shared `NPM_CJS_RUNTIME_SOURCE` evaluates.
//! The runtime object is created once per isolate and is not installed on
//! `globalThis`.

use std::cell::RefCell;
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
const RUNTIME_EXPORT_GLOBAL: &str = "__vaelCjsRequireNpm";
const RUNTIME_OBJECT_GLOBAL: &str = "__vaelCjsRuntimeObject";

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
        })
    }

    /// Shared mint set so the module loader can record a facade it just emitted.
    #[cfg(feature = "npm")]
    pub(crate) fn minted_handle(&self) -> Rc<RefCell<HashSet<String>>> {
        Rc::clone(&self.minted_facades)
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
            let target = npm
                .resolve_cjs_specifier(&parent_url, specifier, is_known_bare_node_module)
                .map_err(map_resolver_error)?;
            return match target {
                NpmCjsTarget::NodeBuiltin(id) => {
                    if shipped_builtin(&id) {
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
                        Err(unsupported_builtin(&id))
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
            if shipped_builtin(&id) {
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
                Err(unsupported_builtin(&id))
            }
        }
        vaeljs_node_core::cjs_local::LocalCjsTarget::File { id, dirname, kind } => {
            policy.authorize(&id);
            Ok(CjsOpDto {
                kind: Some(match kind {
                    vaeljs_node_core::cjs_local::LocalCjsKind::Json => "json".to_owned(),
                    vaeljs_node_core::cjs_local::LocalCjsKind::Cjs => "cjs".to_owned(),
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
        NpmLoadKind::Esm(_) => {
            return Err(CjsHostError {
                code: "ERR_REQUIRE_ESM",
                message: format!(
                    "cannot require() ECMAScript module `{}`: ERR_REQUIRE_ESM",
                    file.url
                ),
            });
        }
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
    root.read_source(id).map_err(|err| CjsHostError {
        code: err.code,
        message: err.message,
    })
}

fn can_create(policy: &NpmCjsPolicy, filename: &str, caller: Option<&str>) -> CjsOpDto {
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
    let caller = caller_url_from_stack(scope);
    can_create(&policy, &filename, caller.as_deref())
}

fn caller_url_from_stack(scope: &mut v8::PinScope<'_, '_>) -> Option<String> {
    let trace = v8::StackTrace::current_stack_trace(scope, 16)?;
    let count = trace.get_frame_count().min(16);
    for index in 0..count {
        let Some(frame) = trace.get_frame(scope, index) else {
            return untrusted_caller();
        };
        // `eval`, `new Function`, and CJS module bodies are `is_eval`. Do not
        // walk past them to the caller of that function. A missing script name
        // is the same class of frame: it is not a bootstrap script.
        // `get_script_name` does not honor `//# sourceURL=`.
        if frame.is_eval() || frame.is_wasm() {
            return untrusted_caller();
        }
        let Some(script) = frame.get_script_name(scope) else {
            return untrusted_caller();
        };
        let name = script.to_rust_string_lossy(scope);
        if name.trim().is_empty() || vaeljs_node_core::cjs_caller::is_untrusted_frame(&name) {
            return untrusted_caller();
        }
        // Skip only known bootstrap names, and only when the frame is not eval.
        if vaeljs_node_core::cjs_caller::is_internal_frame(&name) && !frame.is_eval() {
            continue;
        }
        return Some(name);
    }
    None
}

fn untrusted_caller() -> Option<String> {
    // `None` is the engine-entry allow for local createRequire. An eval frame
    // must not inherit that privilege, and must not be skipped.
    Some(vaeljs_node_core::cjs_caller::UNTRUSTED_CALLER.to_owned())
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

/// Turns classified npm bytes into either real ESM or a facade.
#[cfg(feature = "npm")]
pub(crate) fn source_for_kind(
    url: &str,
    bytes: Vec<u8>,
    file: &NpmResolvedFile,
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
            let names = named_exports(&source);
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

#[cfg(all(feature = "npm", feature = "cjs-exports"))]
fn named_exports(source: &str) -> Vec<String> {
    vaeljs_module_policy::extract_cjs_named_exports(source)
}

#[cfg(all(feature = "npm", not(feature = "cjs-exports")))]
fn named_exports(_source: &str) -> Vec<String> {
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
    loadCjsSource(id) {{
      const loaded = throwCoded(ops.op_npm_cjs_load(capabilityToken, id));
      if (!loaded || typeof loaded.source !== "string") {{
        throw new Error("cjsHost.loadCjsSource must return a string");
      }}
      return loaded.source;
    }},
    canCreateRequire(filename) {{
      // Caller comes from the native V8 stack inside the op, not this argument.
      return ops.op_npm_cjs_can_create_require(capabilityToken, filename);
    }},
    allowFacade(url) {{
      return ops.op_npm_cjs_allow_facade(capabilityToken, url);
    }},
  }}, (id) => processMod.getBuiltinModule(id));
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
    let runtime = js
        .execute_script("<vaeljs:npm-cjs>", runtime_bootstrap_script(&token))
        .map_err(|err| err.to_string())?;
    store_runtime(&mut js.op_state().borrow_mut(), runtime);
    wire_create_require(js)?;
    register_require_npm_module(js)?;
    Ok(())
}

fn runtime_bootstrap_script(token: &str) -> String {
    let token_literal = vaeljs_module_policy::js_string_literal(token);
    format!("{}({token_literal})", runtime_bootstrap_source())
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
  const moduleObj = root && root["node:module"];
  if (!moduleObj) {{
    throw new Error("missing node:module on bootstrap global");
  }}
  moduleObj.createRequire = function createRequire(filename) {{
    return runtime.createRequireForParent(filename);
  }};
  Object.freeze(moduleObj);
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
    let registered =
        crate::runtime::register_native_esm_module(js, RUNTIME_SPECIFIER, runtime_module_source());
    let _ = remove_named_global(js, RUNTIME_EXPORT_GLOBAL);
    registered
}

/// Calls `runLocalCjsFile` on the stored runtime object. Does not publish an op.
pub(crate) fn call_run_local_cjs_file(js: &mut JsRuntime, path: &str) -> Result<(), String> {
    let runtime = runtime_global(js)?;
    set_named_global(js, RUNTIME_OBJECT_GLOBAL, &runtime)?;
    let literal = vaeljs_module_policy::js_string_literal(path);
    let called = js.execute_script(
        "<vaeljs:run-cjs>",
        format!(
            "(function () {{ const runtime = globalThis.{RUNTIME_OBJECT_GLOBAL}; delete globalThis.{RUNTIME_OBJECT_GLOBAL}; return runtime.runLocalCjsFile({literal}); }})()"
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
