//! Module resolution and loading for the local filesystem and optional HTTPS.
//!
//! Executable-extension and path-specifier decisions come from the shared
//! `vaeljs-module-policy` crate, which the separate QuickJS runtime also uses.
//! Engine-specific resolution and reading stay here.
//!
//! Resolution accepts relative paths, absolute paths, `file:` URLs, the
//! canonical built-in specifiers `vael:age`, `vael:assert`, `vael:chars`,
//! `vael:console`, `vael:cron`, `vael:crypto`, `vael:fs`, `vael:os`, `vael:path`,
//! `vael:slices`, `vael:ssh`, `vael:stdio`, `vael:strings`, `vael:test`, `vael:uuid`,
//! `vael:uuid/v4`, and `vael:uuid/v7` ([`crate::builtins`]), and — only when the
//! runtime was created with [`crate::Runtime::with_remote`] — absolute `https:`
//! URLs. That opt-in also enables `jsr:` imports through
//! [`crate::jsr_loader`] and the `gh:` and `github:` GitHub specifiers. A
//! GitHub specifier is parsed and normalized to a credential-free
//! `https://raw.githubusercontent.com/owner/repo/ref/path` URL before it is
//! resolved, so it takes the same remote path as an explicit HTTPS import; see
//! [`vaeljs_remote::github`] for the accepted grammar. Every other scheme is rejected
//! with a reason that names the missing feature instead of failing later inside
//! V8. A bare specifier is never a built-in module, even when it matches a
//! registry name; `age` is rejected where `vael:age` resolves.
//!
//! A relative specifier in a remote module resolves against that module's URL,
//! so it stays remote. A remote module cannot import `file:`; remote code gets
//! no implicit path into the local filesystem. When a fetch follows redirects,
//! the module map registers the module under the final URL and aliases the
//! requested URL to it. That gives the module one identity, makes its relative
//! imports resolve against the final URL, and makes `import.meta.url` the final
//! URL, as a browser does. An installed final-URL observer runs before that
//! registration; the JSR loader uses it to keep an ordinary HTTPS redirect out
//! of a verified registry identity.
//!
//! Each built-in module has exactly one canonical `vael:` specifier. The URL
//! scheme is matched case-insensitively, as URL schemes are, so `VAEL:age` is
//! the same module as `vael:age`. The path is matched against the original
//! specifier, not a URL-normalized one: embedded tab/newline characters and
//! leading or trailing whitespace or control characters are rejected rather
//! than trimmed. The engine caches one instance per canonical URL. Built-in
//! modules are never read from disk.
//!
//! A `.ts`, `.mts`, or `.vts` module is read as text and type-stripped before V8 sees it
//! ([`crate::typescript`]). A file that cannot be reduced to ECMAScript fails
//! with the stripper's reason, naming the module.
//!
//! `with { type: "json" }`, `with { type: "text" }`, and `with { type: "bytes" }`
//! load a default-only module. Any other attribute key or type value fails
//! closed. A `.json` file without `type: "json"` is refused, and a JSON
//! content type is never executed as JavaScript. Attributes on `vael:` and
//! `node:` modules are refused. The runtime's import-attribute callback rejects
//! unknown keys before this loader sees them; this path still fails closed if
//! an unsupported type arrives.

use deno_core::FsModuleLoader;
use deno_core::ModuleLoadOptions;
use deno_core::ModuleLoadReferrer;
use deno_core::ModuleLoadResponse;
use deno_core::ModuleLoader;
use deno_core::ModuleResolveResponse;
use deno_core::ModuleSource;
use deno_core::ModuleSourceCode;
use deno_core::ModuleType;
use deno_core::RequestedModuleType;
use deno_core::ResolutionKind;
use deno_core::url::Url;
use deno_error::JsErrorBox;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use vaeljs_module_policy::is_path_specifier;

use crate::builtins;
use crate::host_bridge::generate_native_module_source;
#[cfg(feature = "npm")]
use crate::npm_loader::{NpmLoader, NpmOptions, NpmReferrerAction};
use crate::typescript;
#[cfg(feature = "npm")]
use std::path::PathBuf;
#[cfg(feature = "npm")]
use vaeljs_manifest::GithubPackageSpecifier;
use vaeljs_manifest::{ImportResolver, NormalizedSpecifier, ResolvedImport};
use vaeljs_module_policy::host::HostModule;
use vaeljs_remote::RemoteClient;
use vaeljs_remote::diagnostic_url;
use vaeljs_remote::display_url;
use vaeljs_remote::github_url;
use vaeljs_remote::validate_url;

pub(crate) use vaeljs_module_policy::{ModuleFormat, module_format};

/// Returns why a requested module type is unsupported, or `None` when it is
/// absent or one of `json`, `text`, or `bytes`.
///
/// Known attribute types are loaded by [`FileModuleLoader::load`]. Unknown
/// types fail closed here so a `with { type: "css" }` clause cannot be ignored
/// and executed as JavaScript.
pub(crate) fn unsupported_module_type(requested: &RequestedModuleType) -> Option<String> {
    match crate::import_with::requested_attr(requested) {
        crate::import_with::RequestedAttr::None | crate::import_with::RequestedAttr::Typed(_) => {
            None
        }
        crate::import_with::RequestedAttr::Unsupported(kind) => {
            Some(crate::import_with::unsupported_type_reason(&kind))
        }
    }
}

/// A callback that sees a remote module's requested and final URLs before
/// registration.
///
/// An error refuses the module. The JSR loader installs one to track ordinary
/// HTTPS identities and to protect verified registry identities.
pub(crate) type FinalUrlObserver = Rc<dyn Fn(&Url, &Url) -> Result<(), String>>;

/// A loader for local and, when enabled, remote ECMAScript and TypeScript
/// modules.
///
/// It uses [`FsModuleLoader`] for local resolution and reads local module files
/// itself, so an I/O failure carries the operating-system error. Specifiers and
/// file types that vaeljs does not implement are rejected with a message that
/// names the missing feature. A TypeScript module that cannot be reduced to
/// ECMAScript is rejected with the stripper's reason.
///
/// With a remote client, `https:` imports are fetched over HTTPS. A relative
/// specifier in a remote module resolves against the importing module's URL, so
/// it stays remote. A remote module cannot import `file:`; that transition is
/// rejected instead of silently reading the local filesystem.
/// Registered embedder [`HostModule`] metadata held by [`FileModuleLoader`].
#[derive(Clone)]
pub(crate) struct HostModuleEntry {
    pub(crate) specifier: String,
    pub(crate) allow_override_builtin: bool,
    pub(crate) native_specifier: String,
    pub(crate) native_source: String,
    pub(crate) wrapper_source: String,
}

/// Collection of validated embedder [`HostModule`]s served by [`FileModuleLoader`].
#[derive(Clone, Default)]
pub(crate) struct HostModuleTable {
    entries: Vec<HostModuleEntry>,
}

impl HostModuleTable {
    pub(crate) fn from_modules(modules: &[HostModule]) -> Self {
        let entries = modules
            .iter()
            .enumerate()
            .map(|(idx, module)| {
                let module_id = u32::try_from(idx).expect("host module count fits u32");
                let native_specifier = module.native_specifier();
                let native_source = generate_native_module_source(module_id, module);
                let wrapper_source = module
                    .esm_wrapper()
                    .map(str::to_owned)
                    .unwrap_or_else(|| module.generate_default_esm_wrapper());
                HostModuleEntry {
                    specifier: module.specifier().to_owned(),
                    allow_override_builtin: module.allows_override_builtin(),
                    native_specifier,
                    native_source,
                    wrapper_source,
                }
            })
            .collect();
        Self { entries }
    }

    /// Returns canonical specifiers of parent host modules that overrode
    /// shipped built-ins (`allow_override_builtin == true`).
    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    pub(crate) fn overridden_builtins(&self) -> Vec<String> {
        let mut out = Vec::new();
        for entry in &self.entries {
            if !entry.allow_override_builtin {
                continue;
            }
            let canonical = if let Some(vael) = builtins::resolve(&entry.specifier)
                .or_else(|| case_insensitive_builtin(&entry.specifier))
            {
                vael.to_owned()
            } else {
                #[cfg(feature = "node-compat")]
                if let Some(node) = crate::node_compat::resolve_specifier(&entry.specifier) {
                    node.to_owned()
                } else {
                    entry.specifier.clone()
                }
                #[cfg(not(feature = "node-compat"))]
                {
                    entry.specifier.clone()
                }
            };
            if !out.contains(&canonical) {
                out.push(canonical);
            }
        }
        out
    }

    fn find_by_specifier(
        &self,
        specifier: &str,
        override_only: Option<bool>,
    ) -> Option<&HostModuleEntry> {
        let match_override = |entry: &HostModuleEntry| match override_only {
            Some(expected) => entry.allow_override_builtin == expected,
            None => true,
        };

        if let Some(entry) = self
            .entries
            .iter()
            .find(|entry| match_override(entry) && entry.specifier == specifier)
        {
            return Some(entry);
        }

        // Case-insensitive `vael:` scheme matching without URL parser whitespace trimming.
        let (scheme, path) = specifier.split_once(':')?;
        if !scheme.eq_ignore_ascii_case("vael") {
            return None;
        }
        if path
            .chars()
            .any(|character| character == ' ' || character.is_ascii_control())
        {
            return None;
        }
        self.entries.iter().find(|entry| {
            match_override(entry)
                && entry
                    .specifier
                    .strip_prefix("vael:")
                    .is_some_and(|entry_path| entry_path == path)
        })
    }

    fn find_native(&self, native_specifier: &str) -> Option<&HostModuleEntry> {
        self.entries
            .iter()
            .find(|entry| entry.native_specifier == native_specifier)
    }

    fn has_specifier(&self, specifier: &str) -> bool {
        self.find_by_specifier(specifier, None).is_some()
    }
}

pub(crate) struct FileModuleLoader {
    remote: Option<RemoteClient>,
    import_resolver: Option<ImportResolver>,
    #[cfg(feature = "npm")]
    npm: std::rc::Rc<NpmLoader>,
    node_compat: bool,
    bare_node_specifiers: bool,
    host_modules: HostModuleTable,
    blocked_builtins: HashSet<String>,
    /// A remote entry module prepared before loading starts.
    ///
    /// The runtime fetches and type-strips an entry before consuming itself, so
    /// a preflight failure leaves it unused. The loader serves that prepared
    /// source to the module map, which registers the module under its final
    /// URL and aliases the requested URL to it.
    entry: RefCell<Option<PreparedEntry>>,
    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    cjs_minted: RefCell<Option<Rc<RefCell<std::collections::HashSet<String>>>>>,
    /// `require(esm)` referrers. `vael:*` from these URLs fails closed.
    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    require_esm: RefCell<Option<Rc<crate::npm_cjs::RequireEsmScope>>>,
    /// Observes the requested and final URLs of a remote module before it is
    /// registered.
    ///
    /// The JSR loader installs this to record an ordinary HTTPS module's
    /// requested and final redirect URLs, and to refuse a redirect onto an
    /// already verified JSR identity before V8 can register a second module
    /// there.
    final_url_observer: RefCell<Option<FinalUrlObserver>>,
}

/// A remote entry module fetched and stripped before V8 sees it.
pub(crate) struct PreparedEntry {
    /// The URL the caller requested, which becomes an alias for `found`.
    pub(crate) requested: Url,
    /// The final URL after redirects.
    pub(crate) found: Url,
    /// ECMAScript source, already type-stripped when needed.
    pub(crate) code: String,
}

impl FileModuleLoader {
    /// Creates a loader. `remote` is `None` when remote loading is disabled.
    #[allow(dead_code)]
    pub(crate) fn new(
        remote: Option<RemoteClient>,
        import_resolver: Option<ImportResolver>,
    ) -> Self {
        Self {
            #[cfg(feature = "npm")]
            npm: std::rc::Rc::new(NpmLoader::new(
                NpmOptions::default(),
                remote.clone(),
                None,
                import_resolver.as_ref().map(|r| r.root_dir().to_path_buf()),
            )),
            remote,
            import_resolver,
            node_compat: true,
            bare_node_specifiers: false,
            host_modules: HostModuleTable::default(),
            blocked_builtins: HashSet::new(),
            entry: RefCell::new(None),
            final_url_observer: RefCell::new(None),
            #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
            cjs_minted: RefCell::new(None),
            #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
            require_esm: RefCell::new(None),
        }
    }

    /// Creates a loader with explicit `npm` options and remote cache directory.
    #[cfg(feature = "npm")]
    pub(crate) fn with_npm(
        remote: Option<RemoteClient>,
        remote_cache_dir: Option<PathBuf>,
        import_resolver: Option<ImportResolver>,
        npm_options: NpmOptions,
    ) -> Self {
        let manifest_root = import_resolver.as_ref().map(|r| r.root_dir().to_path_buf());
        let npm = std::rc::Rc::new(NpmLoader::new(
            npm_options,
            remote.clone(),
            remote_cache_dir,
            manifest_root,
        ));
        Self {
            remote,
            import_resolver,
            npm,
            node_compat: true,
            bare_node_specifiers: false,
            host_modules: HostModuleTable::default(),
            blocked_builtins: HashSet::new(),
            entry: RefCell::new(None),
            final_url_observer: RefCell::new(None),
            #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
            cjs_minted: RefCell::new(None),
            #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
            require_esm: RefCell::new(None),
        }
    }

    /// Records CJS facade URLs minted by this isolate's loader.
    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn set_cjs_minted(&self, minted: Rc<RefCell<std::collections::HashSet<String>>>) {
        *self.cjs_minted.borrow_mut() = Some(minted);
    }

    /// Shares the isolate's `require(esm)` confinement set with this loader.
    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn set_require_esm(&self, scope: Rc<crate::npm_cjs::RequireEsmScope>) {
        *self.require_esm.borrow_mut() = Some(scope);
    }

    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    fn require_esm_scope(&self) -> Option<Rc<crate::npm_cjs::RequireEsmScope>> {
        self.require_esm.borrow().clone()
    }

    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    fn referrer_is_require_esm(&self, referrer: &str) -> bool {
        self.require_esm_scope()
            .is_some_and(|scope| scope.confines(referrer))
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    fn is_allowed_node_builtin_specifier(&self, specifier: &str) -> bool {
        self.node_compat && crate::node_compat::resolve_specifier(specifier).is_some()
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    fn is_confined_eval_or_cjs_referrer(&self, referrer: &str) -> bool {
        #[cfg(not(feature = "npm"))]
        {
            referrer == "<vaeljs:npm-cjs>"
        }
        #[cfg(feature = "npm")]
        {
            // Loaded CJS files carry their `npm://` URL as referrer (the
            // `//# sourceURL=` stamp), not `<vaeljs:npm-cjs>`; the
            // recorded-ID set confines exactly those URLs.
            referrer == "<vaeljs:npm-cjs>"
                || self
                    .require_esm_scope()
                    .is_some_and(|scope| scope.confines_cjs(referrer))
                || (self
                    .require_esm_scope()
                    .is_some_and(|scope| scope.has_confined())
                    && is_untrusted_eval_referrer(referrer))
        }
    }

    /// Whether `JsrModuleLoader` must delegate to `FileModuleLoader` before
    /// matching `jsr:` specifiers (for confined CJS, active `require(esm)`
    /// root resolves, and untrusted `eval`/`new Function` referrers in a
    /// confined graph).
    pub(crate) fn delegates_before_jsr(&self, referrer: &str) -> bool {
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        {
            if self.is_confined_eval_or_cjs_referrer(referrer) {
                return true;
            }
            #[cfg(feature = "npm")]
            if self
                .require_esm_scope()
                .is_some_and(|scope| scope.is_active_root_referrer(referrer))
            {
                return true;
            }
        }
        #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
        let _ = referrer;
        false
    }

    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    fn refuse_require_esm_specifier(&self, referrer: &str, specifier: &str) -> bool {
        self.referrer_is_require_esm(referrer) && is_refused_require_esm_specifier(specifier)
    }

    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    fn note_require_esm_child(&self, referrer: &str, resolved: &str) {
        if let Some(scope) = self.require_esm_scope()
            && scope.confines(referrer)
        {
            scope.note(resolved);
        }
    }

    /// Configures whether canonical `node:*` compatibility modules resolve.
    pub(crate) fn with_node_compat(mut self, enabled: bool) -> Self {
        self.node_compat = enabled;
        self
    }

    /// Allows local `file:` modules to resolve bare Node builtin names.
    pub(crate) fn with_bare_node_specifiers(mut self, enabled: bool) -> Self {
        self.bare_node_specifiers = enabled;
        self
    }

    /// Enables or disables CommonJS facades for `npm:` loads.
    #[cfg(feature = "npm")]
    pub(crate) fn set_npm_cjs(&mut self, enabled: bool) {
        if let Some(npm) = std::rc::Rc::get_mut(&mut self.npm) {
            npm.set_npm_cjs(enabled);
        }
    }

    /// Shared npm loader handle for the CommonJS host.
    #[cfg(feature = "npm")]
    pub(crate) fn npm_handle(&self) -> std::rc::Rc<NpmLoader> {
        std::rc::Rc::clone(&self.npm)
    }

    /// Attaches validated embedder [`HostModule`]s to this loader.
    pub(crate) fn with_host_modules(mut self, host_modules: HostModuleTable) -> Self {
        self.host_modules = host_modules;
        self
    }

    /// Blocks canonical built-in specifiers whose originals were overridden by
    /// the parent runtime's host modules.
    pub(crate) fn with_blocked_builtins(mut self, blocked: Vec<String>) -> Self {
        self.blocked_builtins = blocked.into_iter().collect();
        self
    }

    fn is_blocked_builtin(&self, canonical: &str) -> bool {
        vaeljs_module_policy::is_builtin_blocked(
            canonical,
            self.blocked_builtins.iter().map(String::as_str),
        )
    }

    /// Resolves a `jsr:` specifier mapped by the project's `ImportResolver`
    /// when `referrer` is a local `file:` module.
    ///
    /// Returns `Ok(None)` when there is no resolver, the referrer is not a
    /// `file:` URL, or the mapping did not produce a `jsr:` target.
    pub(crate) fn resolve_jsr_from_manifest(
        &self,
        specifier: &str,
        referrer: &str,
    ) -> Result<Option<String>, JsErrorBox> {
        let Some(resolver) = &self.import_resolver else {
            return Ok(None);
        };
        if !is_file_referrer(referrer) {
            return Ok(None);
        }
        if builtins::resolve(specifier).is_some()
            || case_insensitive_builtin(specifier).is_some()
            || self.host_modules.has_specifier(specifier)
        {
            return Ok(None);
        }
        if specifier
            .split_once(':')
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("node"))
        {
            return Ok(None);
        }
        match resolver.resolve(specifier) {
            Ok(ResolvedImport::Specifier(NormalizedSpecifier::Jsr(jsr))) => {
                Ok(Some(jsr.canonical()))
            }
            Ok(_) => Ok(None),
            Err(error) => Err(JsErrorBox::generic(with_referrer(
                format!("cannot resolve `{}`: {error}", display_specifier(specifier)),
                referrer,
            ))),
        }
    }

    /// Resolves a pinned `jsr:` specifier from `vael.lock` without a remote client.
    #[cfg(feature = "npm")]
    fn resolve_locked_jsr_root(&self, specifier: &str, referrer: &str) -> ModuleResolveResponse {
        let lockfile = match self.npm.lockfile_for_jsr(referrer) {
            Ok(lockfile) => lockfile,
            Err(reason) => {
                return Err(JsErrorBox::generic(with_referrer(
                    format!(
                        "cannot resolve `{}`: {reason}",
                        display_specifier(specifier)
                    ),
                    referrer,
                )));
            }
        };
        let Some(lockfile) = lockfile else {
            return Err(missing_pin_error(specifier, referrer));
        };
        match vaeljs_npm::resolve_locked_specifier(&lockfile, specifier) {
            Ok(module) => self.finish_locked_jsr(&module, referrer),
            Err(vaeljs_npm::LockedJsrError::MissingPin) => {
                Err(missing_pin_error(specifier, referrer))
            }
            Err(error) => Err(JsErrorBox::generic(with_referrer(
                format!("cannot resolve `{}`: {error}", display_specifier(specifier)),
                referrer,
            ))),
        }
    }

    /// Resolves an import from a locked JSR module without a remote client.
    #[cfg(feature = "npm")]
    fn resolve_locked_jsr_child(&self, specifier: &str, referrer: &str) -> ModuleResolveResponse {
        let lockfile = match self.npm.lockfile_for_jsr(referrer) {
            Ok(Some(lockfile)) => lockfile,
            Ok(None) => return Err(missing_pin_error(specifier, referrer)),
            Err(reason) => {
                return Err(JsErrorBox::generic(with_referrer(
                    format!(
                        "cannot resolve `{}`: {reason}",
                        display_specifier(specifier)
                    ),
                    referrer,
                )));
            }
        };
        match vaeljs_npm::resolve_locked_import(&lockfile, referrer, specifier) {
            Ok(vaeljs_npm::LockedJsrImport::Jsr(module)) => {
                self.finish_locked_jsr(&module, referrer)
            }
            Ok(vaeljs_npm::LockedJsrImport::Npm(npm_spec)) => {
                if !self.npm.is_enabled() {
                    return Err(JsErrorBox::generic(with_referrer(
                        format!(
                            "cannot resolve `{}`: npm module resolution is disabled (--no-npm)",
                            display_specifier(&npm_spec)
                        ),
                        referrer,
                    )));
                }
                let Some(dir) = self.npm.jsr_project_dir() else {
                    return Err(missing_pin_error(&npm_spec, referrer));
                };
                let anchor = dir.join("vael.jsonc");
                let file_referrer = Url::from_file_path(&anchor).unwrap_or_else(|_| {
                    Url::from_file_path(dir.join("package.json")).unwrap_or_else(|_| {
                        Url::parse("file:///vael.jsonc").expect("static file URL")
                    })
                });
                self.resolve_npm(&npm_spec, file_referrer.as_str())
            }
            Ok(vaeljs_npm::LockedJsrImport::Node) => Err(JsErrorBox::generic(with_referrer(
                format!(
                    "cannot resolve `{}`: {}",
                    display_specifier(specifier),
                    self.node_unsupported_reason()
                ),
                referrer,
            ))),
            Err(vaeljs_npm::LockedJsrError::MissingPin) => {
                Err(missing_pin_error(specifier, referrer))
            }
            Err(error) => Err(JsErrorBox::generic(with_referrer(
                format!("cannot resolve `{}`: {error}", display_specifier(specifier)),
                referrer,
            ))),
        }
    }

    #[cfg(feature = "npm")]
    fn finish_locked_jsr(
        &self,
        module: &vaeljs_npm::LockedJsrModule,
        referrer: &str,
    ) -> ModuleResolveResponse {
        self.npm.remember_locked_jsr(&module.canonical_url);
        Url::parse(&module.canonical_url).map_err(|error| {
            JsErrorBox::generic(with_referrer(
                format!("cannot resolve `{}`: {error}", module.canonical_url),
                referrer,
            ))
        })
    }

    /// Loads a canonical JSR URL from the CAS when this runtime resolved it as locked.
    #[cfg(feature = "npm")]
    fn load_locked_jsr(&self, url: &Url, requested: &RequestedModuleType) -> ModuleLoadResponse {
        let display = display_url(url);
        let loaded = (|| -> Result<Vec<u8>, String> {
            let lockfile = self
                .npm
                .lockfile_for_jsr(url.as_str())?
                .ok_or_else(missing_jsr_pin_message)?;
            let cas = self.npm.cas_for_jsr()?;
            vaeljs_npm::load_locked_url(&lockfile, &cas, url.as_str())
                .map_err(|error| error.to_string())
        })();
        let bytes = match loaded {
            Ok(bytes) => bytes,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        if let crate::import_with::RequestedAttr::Typed(kind) =
            crate::import_with::requested_attr(requested)
        {
            return attribute_response(url, kind, bytes, None, url.path(), &display);
        }
        if let Err(reason) = crate::import_with::refuse_untyped_json(url.path(), None) {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: {reason}"
            ))));
        }
        let format = match module_format(Path::new(url.path())) {
            Ok(format) => format,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        let code = match format {
            ModuleFormat::JavaScript => ModuleSourceCode::Bytes(bytes.into_boxed_slice().into()),
            ModuleFormat::TypeScript => {
                let text = match String::from_utf8(bytes) {
                    Ok(text) => text,
                    Err(_) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: the TypeScript file is not valid UTF-8"
                        ))));
                    }
                };
                match typescript::strip(url, text) {
                    Ok(stripped) => ModuleSourceCode::String(stripped.into()),
                    Err(reason) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: {reason}"
                        ))));
                    }
                }
            }
        };
        ModuleLoadResponse::Sync(Ok(ModuleSource::new(
            ModuleType::JavaScript,
            code,
            url,
            None,
        )))
    }

    /// Returns verified CAS bytes for a pinned JSR URL, if a pin exists.
    ///
    /// `Ok(None)` means there is no pin. Integrity and absence errors are `Err`
    /// so a remote-on caller can refetch once instead of accepting the disk bytes.
    #[cfg(feature = "npm")]
    pub(crate) fn locked_jsr_bytes(&self, url: &Url) -> Result<Option<Vec<u8>>, String> {
        let Some(lockfile) = self.npm.lockfile_for_jsr(url.as_str())? else {
            return Ok(None);
        };
        let cas = self.npm.cas_for_jsr()?;
        match vaeljs_npm::load_locked_url(&lockfile, &cas, url.as_str()) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(vaeljs_npm::LockedJsrError::MissingPin) => Ok(None),
            Err(vaeljs_npm::LockedJsrError::Other(reason))
                if reason.contains("not in the locked file map") =>
            {
                Ok(None)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    #[cfg(feature = "npm")]
    pub(crate) fn jsr_refetch_allowed(&self) -> bool {
        self.remote.is_some() && !self.npm.npm_offline() && !self.npm.npm_frozen()
    }

    /// Returns whether a configured remote client must not be used for JSR.
    ///
    /// A runtime with `--allow-remote` plus `--offline` or `--frozen-lockfile`
    /// has a remote client and must fail closed. Unit tests inject a registry
    /// without a remote client; those still resolve through that registry.
    #[cfg(feature = "npm")]
    pub(crate) fn jsr_network_blocked(&self) -> bool {
        self.remote.is_some() && !self.jsr_refetch_allowed()
    }

    /// Consults `import_resolver` for a local `file:` referrer.
    ///
    /// Remote (`https:`) and non-`file:` referrers never consult the project's
    /// `ImportResolver`, so remote code cannot escape into local `file:` paths
    /// through `vael.jsonc` mappings or workspace packages.
    fn resolve_with_import_resolver(
        &self,
        specifier: &str,
        referrer: &str,
    ) -> Option<ModuleResolveResponse> {
        let resolver = self.import_resolver.as_ref()?;
        if !is_file_referrer(referrer) {
            return None;
        }
        let resolved = match resolver.resolve(specifier) {
            Ok(resolved) => resolved,
            Err(error) => {
                return Some(Err(JsErrorBox::generic(with_referrer(
                    format!("cannot resolve `{}`: {error}", display_specifier(specifier)),
                    referrer,
                ))));
            }
        };
        match resolved {
            ResolvedImport::Builtin(_) | ResolvedImport::Unmapped => None,
            ResolvedImport::Local(path) => Some(Url::from_file_path(&path).map_err(|()| {
                JsErrorBox::generic(with_referrer(
                    format!(
                        "cannot resolve `{}`: resolved local path is not a valid file: URL",
                        display_specifier(specifier)
                    ),
                    referrer,
                ))
            })),
            ResolvedImport::Specifier(normalized) => match normalized {
                NormalizedSpecifier::Path(_) => unreachable!("local paths map to Local"),
                NormalizedSpecifier::FileUrl(file_url) => {
                    let parsed = match Url::parse(&file_url) {
                        Ok(url) if url.scheme() == "file" && url.to_file_path().is_ok() => Ok(url),
                        _ => Err(JsErrorBox::generic(with_referrer(
                            format!(
                                "cannot resolve `{}`: invalid file: URL target",
                                display_specifier(specifier)
                            ),
                            referrer,
                        ))),
                    };
                    Some(parsed)
                }
                NormalizedSpecifier::Https(https_url) => match Url::parse(&https_url) {
                    Ok(url) => Some(self.resolve_https(url)),
                    Err(error) => Some(Err(JsErrorBox::generic(with_referrer(
                        format!("cannot resolve `{}`: {error}", display_specifier(specifier)),
                        referrer,
                    )))),
                },
                NormalizedSpecifier::GithubPackage(package) => {
                    #[cfg(feature = "npm")]
                    {
                        Some(self.resolve_github_package(&package, None, referrer))
                    }
                    #[cfg(not(feature = "npm"))]
                    {
                        let _ = package;
                        Some(Err(JsErrorBox::generic(with_referrer(
                            "github package loading requires the npm feature".to_owned(),
                            referrer,
                        ))))
                    }
                }
                NormalizedSpecifier::Gh(gh) => match Url::parse(&gh.canonical()) {
                    Ok(url) => Some(self.resolve_https(url)),
                    Err(error) => Some(Err(JsErrorBox::generic(with_referrer(
                        format!("cannot resolve `{}`: {error}", display_specifier(specifier)),
                        referrer,
                    )))),
                },
                NormalizedSpecifier::Jsr(jsr) => {
                    #[cfg(feature = "npm")]
                    if self.remote.is_none() {
                        return Some(self.resolve_locked_jsr_root(&jsr.canonical(), referrer));
                    }
                    let reason = self
                        .unsupported_specifier(&jsr.canonical(), referrer)
                        .unwrap_or_else(|| {
                            with_referrer(
                                format!(
                                    "cannot resolve `{}`: {}",
                                    jsr.canonical(),
                                    missing_jsr_pin_message()
                                ),
                                referrer,
                            )
                        });
                    Some(Err(JsErrorBox::generic(reason)))
                }
                NormalizedSpecifier::Npm(npm) => {
                    #[cfg(feature = "npm")]
                    {
                        if self.npm.is_enabled() {
                            return Some(self.resolve_npm(&npm.canonical(), referrer));
                        }
                        Some(Err(JsErrorBox::generic(with_referrer(
                            format!(
                                "cannot resolve `{}`: npm module resolution is disabled (--no-npm)",
                                npm.canonical()
                            ),
                            referrer,
                        ))))
                    }
                    #[cfg(not(feature = "npm"))]
                    {
                        let reason = self
                            .unsupported_specifier(&npm.canonical(), referrer)
                            .unwrap_or_else(|| {
                                with_referrer(
                                    format!(
                                        "cannot resolve `{}`: npm: modules are not implemented",
                                        npm.canonical()
                                    ),
                                    referrer,
                                )
                            });
                        Some(Err(JsErrorBox::generic(reason)))
                    }
                }
                NormalizedSpecifier::Node(node) => {
                    #[cfg(feature = "node-compat")]
                    if self.node_compat
                        && let Some(canonical) = crate::node_compat::resolve_specifier(&node)
                    {
                        if self.is_blocked_builtin(canonical) {
                            return Some(Err(JsErrorBox::generic(with_referrer(
                                format!(
                                    "cannot resolve `{}`: built-in module is disabled",
                                    display_specifier(&node)
                                ),
                                referrer,
                            ))));
                        }
                        return Some(builtin_url(canonical));
                    }
                    let reason = self
                        .unsupported_specifier(&node, referrer)
                        .unwrap_or_else(|| with_referrer(self.node_unsupported_reason(), referrer));
                    Some(Err(JsErrorBox::generic(reason)))
                }
                NormalizedSpecifier::Bare(bare) => {
                    let reason = self
                        .unsupported_specifier(&bare, referrer)
                        .unwrap_or_else(|| {
                            with_referrer(
                                format!(
                                    "cannot resolve `{}`: bare import-map targets are not implemented",
                                    display_specifier(&bare)
                                ),
                                referrer,
                            )
                        });
                    Some(Err(JsErrorBox::generic(reason)))
                }
            },
        }
    }

    /// Installs a URL observer.
    ///
    /// The observer runs after a remote module is fetched and prepared, and
    /// before the `ModuleSource` that registers it is returned. It receives the
    /// requested URL and the final redirect URL. An error prevents registration.
    pub(crate) fn set_final_url_observer(&self, observer: FinalUrlObserver) {
        *self.final_url_observer.borrow_mut() = Some(observer);
    }

    /// Runs the final-URL observer, when one is installed.
    fn observe_final_url(&self, requested: &Url, final_url: &Url) -> Result<(), String> {
        let observer = self.final_url_observer.borrow();
        match observer.as_ref() {
            Some(observer) => observer(requested, final_url),
            None => Ok(()),
        }
    }

    /// Stores the prepared remote entry for the next load.
    pub(crate) fn set_entry(&self, entry: PreparedEntry) {
        *self.entry.borrow_mut() = Some(entry);
    }

    /// Takes the prepared entry when `specifier` is the requested entry URL.
    fn take_entry(&self, specifier: &Url) -> Option<PreparedEntry> {
        let entry = self.entry.borrow_mut().take();
        match entry {
            Some(entry) if entry.requested == *specifier => Some(entry),
            other => {
                *self.entry.borrow_mut() = other;
                None
            }
        }
    }

    /// Resolves a specifier from a remote referrer.
    fn resolve_from_remote(
        &self,
        specifier: &str,
        referrer: &str,
        base: &Url,
    ) -> ModuleResolveResponse {
        if is_relative_path(specifier) {
            let joined = base.join(specifier).map_err(|error| {
                JsErrorBox::generic(format!(
                    "cannot resolve `{}` from {}: {error}",
                    display_specifier(specifier),
                    display_referrer(referrer)
                ))
            })?;
            return self.resolve_https(joined);
        }

        let specifier_url = match Url::parse(specifier) {
            Ok(url) => url,
            Err(error) => {
                // A bare name has no URL base to resolve against. Reject it
                // with the same explanation as a bare name from a local
                // importer instead of a parser message about a missing base.
                if let Some(reason) = self.unsupported_specifier(specifier, referrer) {
                    return Err(JsErrorBox::generic(reason));
                }
                return Err(JsErrorBox::generic(format!(
                    "cannot resolve `{}` from {}: {error}",
                    display_specifier(specifier),
                    display_referrer(referrer)
                )));
            }
        };
        match specifier_url.scheme() {
            "https" => self.resolve_https(specifier_url),
            "http" => Err(JsErrorBox::generic(with_referrer(
                "remote module URLs must use https:, not http:".to_string(),
                referrer,
            ))),
            "file" => Err(JsErrorBox::generic(with_referrer(
                "a remote module cannot import a file: URL; remote code may not read local files"
                    .to_string(),
                referrer,
            ))),
            _ => Err(JsErrorBox::generic(with_referrer(
                self.unsupported_scheme(&specifier_url),
                referrer,
            ))),
        }
    }

    /// Accepts an HTTPS module URL when remote loading is enabled.
    fn resolve_https(&self, url: Url) -> ModuleResolveResponse {
        if self.remote.is_none() {
            return Err(JsErrorBox::generic(
                "remote module loading is disabled; create the Runtime with remote loading enabled"
                    .to_string(),
            ));
        }
        validate_url(&url).map_err(|error| JsErrorBox::generic(error.to_string()))?;
        Ok(url)
    }

    #[cfg(feature = "npm")]
    fn resolve_npm(&self, specifier: &str, referrer: &str) -> ModuleResolveResponse {
        self.npm
            .resolve_npm_specifier(specifier, referrer)
            .map_err(|reason| {
                JsErrorBox::generic(with_referrer(
                    format!(
                        "cannot resolve `{}`: {reason}",
                        display_specifier(specifier)
                    ),
                    referrer,
                ))
            })
    }

    #[cfg(feature = "npm")]
    fn resolve_from_npm_referrer(&self, specifier: &str, referrer: &str) -> ModuleResolveResponse {
        let referrer_url = Url::parse(referrer).map_err(|error| {
            JsErrorBox::generic(with_referrer(
                format!("cannot resolve `{}`: {error}", display_specifier(specifier)),
                referrer,
            ))
        })?;
        #[cfg(feature = "node-compat")]
        if self.node_compat
            && is_bare_node_candidate(specifier)
            && is_known_bare_node_module(specifier)
            && let Ok(false) = self.npm.referrer_declares_package(&referrer_url, specifier)
        {
            let node_spec = format!("node:{specifier}");
            if let Some(canonical) = crate::node_compat::resolve_specifier(&node_spec) {
                if self.is_blocked_builtin(canonical) {
                    return Err(JsErrorBox::generic(with_referrer(
                        format!(
                            "cannot resolve `{}`: built-in module is disabled",
                            display_specifier(specifier)
                        ),
                        referrer,
                    )));
                }
                return builtin_url(canonical);
            }
            return Err(JsErrorBox::generic(with_referrer(
                format!(
                    "cannot resolve `{}`: {}",
                    display_specifier(&node_spec),
                    self.node_unsupported_reason()
                ),
                referrer,
            )));
        }
        match self.npm.resolve_from_npm_referrer(&referrer_url, specifier) {
            Ok(NpmReferrerAction::ResolvedUrl(url)) => Ok(url),
            Ok(NpmReferrerAction::DelegateVaelBuiltin(canonical_or_spec)) => {
                #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
                if self.referrer_is_require_esm(referrer) {
                    return Err(JsErrorBox::generic(with_referrer(
                        format!("require(esm) cannot load `{canonical_or_spec}`"),
                        referrer,
                    )));
                }
                if let Some(entry) = self
                    .host_modules
                    .find_by_specifier(&canonical_or_spec, Some(true))
                {
                    return dynamic_builtin_url(&entry.specifier);
                }
                if let Some(canonical) = builtins::resolve(&canonical_or_spec)
                    .or_else(|| case_insensitive_builtin(&canonical_or_spec))
                {
                    if self.is_blocked_builtin(canonical) {
                        return Err(JsErrorBox::generic(with_referrer(
                            format!(
                                "cannot resolve `{}`: built-in module is disabled",
                                display_specifier(&canonical_or_spec)
                            ),
                            referrer,
                        )));
                    }
                    return builtin_url(canonical);
                }
                if let Some(entry) = self
                    .host_modules
                    .find_by_specifier(&canonical_or_spec, Some(false))
                {
                    return dynamic_builtin_url(&entry.specifier);
                }
                let reason = self
                    .unsupported_specifier(&canonical_or_spec, referrer)
                    .unwrap_or_else(|| {
                        with_referrer(
                            format!("cannot resolve `{}`", display_specifier(&canonical_or_spec)),
                            referrer,
                        )
                    });
                Err(JsErrorBox::generic(reason))
            }
            Ok(NpmReferrerAction::DelegateNodeBuiltin(node_spec)) => {
                #[cfg(feature = "node-compat")]
                if self.node_compat
                    && let Some(canonical) = crate::node_compat::resolve_specifier(&node_spec)
                {
                    if self.is_blocked_builtin(canonical) {
                        return Err(JsErrorBox::generic(with_referrer(
                            format!(
                                "cannot resolve `{}`: built-in module is disabled",
                                display_specifier(specifier)
                            ),
                            referrer,
                        )));
                    }
                    return builtin_url(canonical);
                }
                let reason = self
                    .unsupported_specifier(&node_spec, referrer)
                    .unwrap_or_else(|| {
                        with_referrer(
                            format!(
                                "cannot resolve `{}`: {}",
                                display_specifier(&node_spec),
                                self.node_unsupported_reason()
                            ),
                            referrer,
                        )
                    });
                Err(JsErrorBox::generic(reason))
            }
            Err(reason) => Err(JsErrorBox::generic(with_referrer(
                format!(
                    "cannot resolve `{}`: {reason}",
                    display_specifier(specifier)
                ),
                referrer,
            ))),
        }
    }
}

impl ModuleLoader for FileModuleLoader {
    fn resolve(
        &self,
        specifier: &str,
        referrer: &str,
        kind: ResolutionKind,
    ) -> ModuleResolveResponse {
        #[cfg(feature = "node-compat")]
        if referrer.starts_with(vaeljs_node_core::vm::ORIGIN_PREFIX) {
            return Err(JsErrorBox::from_err(crate::node_compat::NodeOpError::new(
                "TypeError",
                Some("ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING"),
                "Dynamic import is not available to VM code",
            )));
        }
        // 0. Internal `vael-host-native:*` modules: strictly locked to their
        // owning `HostModule` wrapper referrer.
        #[cfg(feature = "node-compat")]
        if specifier == crate::node_compat::NODE_INTERNAL_REGISTRY_SPECIFIER
            || specifier.eq_ignore_ascii_case(crate::node_compat::NODE_INTERNAL_REGISTRY_SPECIFIER)
        {
            if self.node_compat
                && referrer.starts_with("node:")
                && crate::node_compat::resolve_specifier(referrer).is_some()
            {
                return dynamic_builtin_url(crate::node_compat::NODE_INTERNAL_REGISTRY_SPECIFIER);
            }
            return Err(JsErrorBox::generic(with_referrer(
                format!(
                    "access denied for `{}`: internal node registry may only be imported by node: builtins",
                    display_specifier(specifier)
                ),
                referrer,
            )));
        }
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if specifier == crate::npm_cjs::RUNTIME_SPECIFIER
            || specifier.eq_ignore_ascii_case(crate::npm_cjs::RUNTIME_SPECIFIER)
        {
            if crate::npm_cjs::runtime_referrer_allowed(referrer) {
                return dynamic_builtin_url(crate::npm_cjs::RUNTIME_SPECIFIER);
            }
            return Err(JsErrorBox::generic(with_referrer(
                format!(
                    "access denied for `{}`: internal CommonJS runtime may only be imported from npm: packages",
                    display_specifier(specifier)
                ),
                referrer,
            )));
        }
        if is_native_host_scheme_ci(specifier) {
            if let Some(entry) = self.host_modules.find_native(specifier)
                && referrer == entry.specifier
            {
                return dynamic_builtin_url(&entry.native_specifier);
            }
            return Err(JsErrorBox::generic(with_referrer(
                format!(
                    "access denied for `{}`: internal host native module may only be imported by its owning host module wrapper",
                    display_specifier(specifier)
                ),
                referrer,
            )));
        }

        // `op_import_sync` resolves its root with referrer `"."`. Accept only
        // the one `npm://` URL `prepare_require_esm` armed. Any other specifier
        // on that referrer is refused, so `op_import_sync("vael:fs")` and
        // `op_import_sync("npm://other-instance/...")` cannot skip the npm
        // referrer resolver. Child imports keep their parent URL as referrer
        // and go through `resolve_from_npm_referrer`.
        #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
        if let Some(scope) = self.require_esm_scope() {
            match scope.root_resolve(referrer, specifier) {
                crate::npm_cjs::RequireEsmRootResolve::Accept => {
                    return Url::parse(specifier).map_err(|error| {
                        JsErrorBox::generic(with_referrer(error.to_string(), referrer))
                    });
                }
                crate::npm_cjs::RequireEsmRootResolve::Refuse => {
                    return Err(JsErrorBox::generic(with_referrer(
                        format!(
                            "require(esm) cannot load `{}`",
                            display_specifier(specifier)
                        ),
                        referrer,
                    )));
                }
                crate::npm_cjs::RequireEsmRootResolve::Pass => {}
            }
        }

        // Untrusted `eval`/`new Function` dynamic imports after any `require(esm)` or
        // `npm://` CJS load, and imports from `<vaeljs:npm-cjs>`, may load only
        // `node:*` builtins (when `node-compat` is enabled). Checked before
        // `host_modules` overrides so host overrides cannot be reached either.
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if self.is_confined_eval_or_cjs_referrer(referrer)
            && !self.is_allowed_node_builtin_specifier(specifier)
        {
            return Err(JsErrorBox::generic(with_referrer(
                format!(
                    "require(esm) cannot load `{}`",
                    display_specifier(specifier)
                ),
                referrer,
            )));
        }

        // `require(esm)` must not gain `vael:*`, `file:`, or `http(s):` even
        // when the specifier is resolved before the npm referrer branch, and
        // even when the import is dynamic and runs after `require()` returns.
        #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
        if self.refuse_require_esm_specifier(referrer, specifier) {
            return Err(JsErrorBox::generic(with_referrer(
                format!(
                    "require(esm) cannot load `{}`",
                    display_specifier(specifier)
                ),
                referrer,
            )));
        }

        // 0b. Opt-in `HostModule` built-in overrides (checked before built-ins).
        if let Some(entry) = self.host_modules.find_by_specifier(specifier, Some(true)) {
            // No `npm:` referrer — ESM package file or loaded CJS file
            // alike — may reach a custom host override; only an allowed
            // `node:*` builtin specifier passes this gate.
            #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
            if (is_npm_referrer(referrer)
                || self.referrer_is_require_esm(referrer)
                || self.is_confined_eval_or_cjs_referrer(referrer))
                && !self.is_allowed_node_builtin_specifier(specifier)
            {
                return Err(JsErrorBox::generic(with_referrer(
                    format!(
                        "require(esm) cannot load `{}`",
                        display_specifier(specifier)
                    ),
                    referrer,
                )));
            }
            return dynamic_builtin_url(&entry.specifier);
        }

        // 1. `vael:*` built-ins (always canonical, never hijacked).
        if let Some(canonical) =
            builtins::resolve(specifier).or_else(|| case_insensitive_builtin(specifier))
        {
            if self.is_blocked_builtin(canonical) {
                return Err(JsErrorBox::generic(with_referrer(
                    format!(
                        "cannot resolve `{}`: built-in module is disabled",
                        display_specifier(specifier)
                    ),
                    referrer,
                )));
            }
            return builtin_url(canonical);
        }
        // 2. `node:*` built-ins (never hijacked by import maps or package.json).
        #[cfg(feature = "node-compat")]
        if self.node_compat
            && let Some(canonical) = crate::node_compat::resolve_specifier(specifier)
        {
            if self.is_blocked_builtin(canonical) {
                return Err(JsErrorBox::generic(with_referrer(
                    format!(
                        "cannot resolve `{}`: built-in module is disabled",
                        display_specifier(specifier)
                    ),
                    referrer,
                )));
            }
            return builtin_url(canonical);
        }
        if is_node_scheme_ci(specifier) {
            return Err(JsErrorBox::generic(with_referrer(
                format!(
                    "cannot resolve `{}`: {}",
                    display_specifier(specifier),
                    self.node_unsupported_reason()
                ),
                referrer,
            )));
        }

        // Imports issued from inside an already-resolved `npm://` package stay
        // strictly inside the package's verified CAS tree & declared dependencies.
        #[cfg(feature = "npm")]
        if is_npm_referrer(referrer) {
            let resolved = self.resolve_from_npm_referrer(specifier, referrer);
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            if let Ok(url) = &resolved {
                self.note_require_esm_child(referrer, url.as_str());
            }
            return resolved;
        }
        #[cfg(feature = "npm")]
        if is_github_pkg_referrer(referrer) {
            return self.resolve_from_github_pkg(specifier, referrer);
        }
        if is_user_github_pkg(specifier) {
            return Err(JsErrorBox::generic(with_referrer(
                "github-pkg: URLs are internal and cannot be imported".to_owned(),
                referrer,
            )));
        }

        // 2b. Non-override embedder `HostModule`s (checked before `vael.jsonc`
        // and `package.json` so manifests cannot shadow host modules).
        if let Some(entry) = self.host_modules.find_by_specifier(specifier, Some(false)) {
            return dynamic_builtin_url(&entry.specifier);
        }

        // 3. `vael.jsonc` `imports` / workspace members.
        if let Some(resolved) = self.resolve_with_import_resolver(specifier, referrer) {
            return resolved;
        }

        // 4. Explicit `npm:...` specifiers from local `file:` referrers.
        if is_npm_scheme_ci(specifier) && is_file_referrer(referrer) {
            #[cfg(feature = "npm")]
            {
                if self.npm.is_enabled() {
                    return self.resolve_npm(specifier, referrer);
                }
                return Err(JsErrorBox::generic(with_referrer(
                    format!(
                        "cannot resolve `{}`: npm module resolution is disabled (--no-npm)",
                        display_specifier(specifier)
                    ),
                    referrer,
                )));
            }
        }

        // 5. Nearest project `package.json` dependencies / devDependencies / `#imports`.
        #[cfg(feature = "npm")]
        if self.npm.is_enabled() && is_file_referrer(referrer) {
            match self.npm.resolve_project_specifier(specifier, referrer) {
                Ok(Some(url)) => return Ok(url),
                Ok(None) => {}
                Err(reason) => {
                    return Err(JsErrorBox::generic(with_referrer(
                        format!(
                            "cannot resolve `{}`: {reason}",
                            display_specifier(specifier)
                        ),
                        referrer,
                    )));
                }
            }
        }

        // 5b. Opt-in bare Node builtins for local `file:` modules (Phase 2b).
        #[cfg(feature = "node-compat")]
        if self.bare_node_specifiers
            && self.node_compat
            && is_file_referrer(referrer)
            && vaeljs_node_core::canonical::is_known_bare_node_module(specifier)
        {
            let node_spec = format!("node:{specifier}");
            if let Some(canonical) = crate::node_compat::resolve_specifier(&node_spec) {
                if self.is_blocked_builtin(canonical) {
                    return Err(JsErrorBox::generic(with_referrer(
                        format!(
                            "cannot resolve `{}`: built-in module is disabled",
                            display_specifier(specifier)
                        ),
                        referrer,
                    )));
                }
                return builtin_url(canonical);
            }
            return Err(JsErrorBox::generic(with_referrer(
                format!(
                    "cannot resolve `{}`: {}",
                    display_specifier(&node_spec),
                    self.node_unsupported_reason()
                ),
                referrer,
            )));
        }

        #[cfg(feature = "npm")]
        if GithubPackageSpecifier::is_package_form(specifier) {
            return match GithubPackageSpecifier::parse(specifier) {
                Ok(package) => self.resolve_github_package(&package, None, referrer),
                Err(error) => Err(JsErrorBox::generic(with_referrer(
                    error.to_string(),
                    referrer,
                ))),
            };
        }
        #[cfg(feature = "npm")]
        if let Some(resolver) = &self.import_resolver
            && let Some((package, subpath)) = resolver.github_package_import(specifier)
        {
            return self.resolve_github_package(&package, subpath.as_deref(), referrer);
        }

        // 6. `gh:` / `github:` / `https:` / local files.
        // `gh:` and `github:` are not a transport of their own: they name one
        // credential-free raw HTTPS URL. Resolving them here, before the
        // referrer branch, makes them work from a local or a remote importer.
        if let Some(github) = github_url(specifier) {
            return match github {
                Ok(url) => self.resolve_https(url),
                // The parser's reason is fixed text. The specifier itself is
                // never echoed: a `gh:` URL is opaque to `url`, so its path can
                // hold `user:secret@host` or a query-like token that no URL
                // redaction would remove.
                Err(reason) => Err(JsErrorBox::generic(with_referrer(reason, referrer))),
            };
        }

        if let Ok(base) = Url::parse(referrer)
            && base.scheme() == "https"
        {
            #[cfg(feature = "npm")]
            if self.remote.is_none() && vaeljs_npm::is_jsr_module_url(referrer) {
                return self.resolve_locked_jsr_child(specifier, referrer);
            }
            if self.remote.is_none() {
                return Err(JsErrorBox::generic(
                    "remote module loading is disabled; create the Runtime with remote loading enabled"
                        .to_string(),
                ));
            }
            return self.resolve_from_remote(specifier, referrer, &base);
        }
        #[cfg(feature = "npm")]
        if self.remote.is_none() && specifier.starts_with("jsr:") {
            return self.resolve_locked_jsr_root(specifier, referrer);
        }

        if let Ok(url) = Url::parse(specifier) {
            match url.scheme() {
                "https" => return self.resolve_https(url),
                "http" => {
                    return Err(JsErrorBox::generic(with_referrer(
                        "remote module URLs must use https:, not http:".to_string(),
                        referrer,
                    )));
                }
                _ => {}
            }
        }
        if let Some(reason) = self.unsupported_specifier(specifier, referrer) {
            return Err(JsErrorBox::generic(reason));
        }
        FsModuleLoader.resolve(specifier, referrer, kind)
    }

    fn load(
        &self,
        module_specifier: &deno_core::ModuleSpecifier,
        maybe_referrer: Option<&ModuleLoadReferrer>,
        options: ModuleLoadOptions,
    ) -> ModuleLoadResponse {
        let display = display_url(module_specifier);
        if let Some(reason) = unsupported_module_type(&options.requested_module_type) {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: {reason}"
            ))));
        }
        let typed = matches!(
            crate::import_with::requested_attr(&options.requested_module_type),
            crate::import_with::RequestedAttr::Typed(_)
        );
        if typed && attribute_specifier_forbidden(module_specifier) {
            let kind = options.requested_module_type.as_str().unwrap_or("unknown");
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE: import attribute `type: \"{kind}\"` is not supported on `{display}`"
            ))));
        }
        #[cfg(feature = "node-compat")]
        if module_specifier.as_str() == crate::node_compat::NODE_INTERNAL_REGISTRY_SPECIFIER {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: access denied for internal node registry"
            ))));
        }
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if module_specifier.as_str() == crate::npm_cjs::RUNTIME_SPECIFIER {
            let referrer_ok = maybe_referrer.is_some_and(|referrer| {
                crate::npm_cjs::runtime_referrer_allowed(referrer.specifier.as_str())
            });
            if referrer_ok {
                return ModuleLoadResponse::Sync(Ok(ModuleSource::new(
                    ModuleType::JavaScript,
                    ModuleSourceCode::String(crate::npm_cjs::runtime_module_source().into()),
                    module_specifier,
                    None,
                )));
            }
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: access denied for internal CommonJS runtime"
            ))));
        }
        if is_native_host_scheme_ci(module_specifier.as_str()) {
            if let Some(entry) = self.host_modules.find_native(module_specifier.as_str())
                && maybe_referrer
                    .is_some_and(|referrer| referrer.specifier.as_str() == entry.specifier)
            {
                return ModuleLoadResponse::Sync(Ok(ModuleSource::new(
                    ModuleType::JavaScript,
                    ModuleSourceCode::String(entry.native_source.clone().into()),
                    module_specifier,
                    None,
                )));
            }
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: access denied for internal host native module"
            ))));
        }
        if let Some(entry) = self
            .host_modules
            .find_by_specifier(module_specifier.as_str(), Some(true))
        {
            return ModuleLoadResponse::Sync(Ok(ModuleSource::new(
                ModuleType::JavaScript,
                ModuleSourceCode::String(entry.wrapper_source.clone().into()),
                module_specifier,
                None,
            )));
        }
        if let Some(source) = builtins::source(module_specifier) {
            return ModuleLoadResponse::Sync(Ok(ModuleSource::new(
                ModuleType::JavaScript,
                ModuleSourceCode::String(source.to_string().into()),
                module_specifier,
                None,
            )));
        }
        #[cfg(feature = "node-compat")]
        if self.node_compat
            && module_specifier.scheme() == "node"
            && let Some(source) = crate::node_compat::facade_source(module_specifier.as_str())
        {
            if self.is_blocked_builtin(module_specifier.as_str()) {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: built-in module is disabled"
                ))));
            }
            return ModuleLoadResponse::Sync(Ok(ModuleSource::new(
                ModuleType::JavaScript,
                ModuleSourceCode::String(deno_core::ModuleCodeString::from_static(source)),
                module_specifier,
                None,
            )));
        }
        if let Some(entry) = self
            .host_modules
            .find_by_specifier(module_specifier.as_str(), Some(false))
        {
            return ModuleLoadResponse::Sync(Ok(ModuleSource::new(
                ModuleType::JavaScript,
                ModuleSourceCode::String(entry.wrapper_source.clone().into()),
                module_specifier,
                None,
            )));
        }
        #[cfg(feature = "npm")]
        if module_specifier.scheme() == "npm" {
            if typed {
                return self.load_npm_attribute(module_specifier, &options.requested_module_type);
            }
            return self.load_npm(module_specifier);
        }
        #[cfg(feature = "npm")]
        if module_specifier.scheme() == "github-pkg" {
            if typed {
                return self
                    .load_github_attribute(module_specifier, &options.requested_module_type);
            }
            return self.load_github_pkg(module_specifier);
        }
        if module_specifier.scheme() == "https" {
            #[cfg(feature = "npm")]
            if self.remote.is_none() && self.npm.is_locked_jsr_url(module_specifier.as_str()) {
                return self.load_locked_jsr(module_specifier, &options.requested_module_type);
            }
            if typed {
                return self
                    .load_remote_attribute(module_specifier, &options.requested_module_type);
            }
            if let Some(entry) = self.take_entry(module_specifier) {
                if let Err(reason) = self.observe_final_url(module_specifier, &entry.found) {
                    return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                        "cannot load {display}: {reason}"
                    ))));
                }
                return ModuleLoadResponse::Sync(Ok(ModuleSource::new_with_redirect(
                    ModuleType::JavaScript,
                    ModuleSourceCode::String(entry.code.into()),
                    module_specifier,
                    &entry.found,
                    None,
                )));
            }
            return self.load_remote(module_specifier);
        }
        let Ok(path) = module_specifier.to_file_path() else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: only file: and https: URLs are supported"
            ))));
        };
        if typed {
            return self.load_file_attribute(
                module_specifier,
                &path,
                &options.requested_module_type,
            );
        }
        if let Err(reason) = crate::import_with::refuse_untyped_json(&path.to_string_lossy(), None)
        {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: {reason}"
            ))));
        }
        let format = match module_format(&path) {
            Ok(format) => format,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        let source = match format {
            ModuleFormat::JavaScript => match std::fs::read(&path) {
                Ok(code) => ModuleSourceCode::Bytes(code.into_boxed_slice().into()),
                Err(source) => {
                    return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                        "cannot load {display}: {source}"
                    ))));
                }
            },
            ModuleFormat::TypeScript => {
                let code = match std::fs::read_to_string(&path) {
                    Ok(code) => code,
                    Err(source) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: {source}"
                        ))));
                    }
                };
                match typescript::strip(module_specifier, code) {
                    Ok(code) => ModuleSourceCode::String(code.into()),
                    Err(reason) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: {reason}"
                        ))));
                    }
                }
            }
        };
        ModuleLoadResponse::Sync(Ok(ModuleSource::new(
            ModuleType::JavaScript,
            source,
            module_specifier,
            None,
        )))
    }
}

fn attribute_specifier_forbidden(specifier: &Url) -> bool {
    matches!(
        specifier.scheme(),
        "vael" | "node" | "vael-host-native" | "vael-npm-cjs" | "vael-node-internal"
    ) || vaeljs_module_policy::import_attr::is_builtin_or_host_specifier(specifier.as_str())
}

fn attribute_response(
    specifier: &Url,
    kind: vaeljs_module_policy::import_attr::ImportAttrKind,
    bytes: Vec<u8>,
    content_type: Option<&str>,
    path_for_policy: &str,
    display: &str,
) -> ModuleLoadResponse {
    match crate::import_with::attribute_module_source(
        specifier,
        kind,
        bytes,
        content_type,
        path_for_policy,
    ) {
        Ok(source) => ModuleLoadResponse::Sync(Ok(source)),
        Err(reason) => {
            let error = if reason.starts_with("SyntaxError") {
                JsErrorBox::new("SyntaxError", format!("cannot load {display}: {reason}"))
            } else {
                JsErrorBox::type_error(format!("cannot load {display}: {reason}"))
            };
            ModuleLoadResponse::Sync(Err(error))
        }
    }
}

fn read_local_attribute_bytes(path: &Path, display: &str) -> Result<Vec<u8>, JsErrorBox> {
    use std::io::Read;
    let limit = vaeljs_module_policy::import_attr::MAX_ATTRIBUTE_MODULE_BYTES as u64 + 1;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(source) => {
            return Err(JsErrorBox::generic(format!(
                "cannot load {display}: {source}"
            )));
        }
    };
    let mut bytes = Vec::new();
    if let Err(source) = file.by_ref().take(limit).read_to_end(&mut bytes) {
        return Err(JsErrorBox::generic(format!(
            "cannot load {display}: {source}"
        )));
    }
    Ok(bytes)
}

impl FileModuleLoader {
    fn load_file_attribute(
        &self,
        specifier: &Url,
        path: &Path,
        requested: &RequestedModuleType,
    ) -> ModuleLoadResponse {
        let display = display_url(specifier);
        let crate::import_with::RequestedAttr::Typed(kind) =
            crate::import_with::requested_attr(requested)
        else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: {}",
                crate::import_with::unsupported_type_reason("unknown")
            ))));
        };
        let bytes = match read_local_attribute_bytes(path, &display) {
            Ok(bytes) => bytes,
            Err(error) => return ModuleLoadResponse::Sync(Err(error)),
        };
        attribute_response(
            specifier,
            kind,
            bytes,
            None,
            &path.to_string_lossy(),
            &display,
        )
    }

    /// Loads an HTTPS module with the configured remote client.
    fn load_remote(&self, module_specifier: &Url) -> ModuleLoadResponse {
        let display = display_url(module_specifier);
        let Some(remote) = &self.remote else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: remote module loading is disabled"
            ))));
        };
        if let Err(reason) = validate_url(module_specifier) {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: {reason}"
            ))));
        }
        let fetched = match remote.fetch(module_specifier) {
            Ok(fetched) => fetched,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        if let Err(reason) = crate::import_with::refuse_untyped_json(
            fetched.final_url.path(),
            fetched.content_type.as_deref(),
        ) {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: {reason}"
            ))));
        }
        // A redirect can change the extension. The format follows the final
        // URL, just as the module identity and relative-import base do.
        let format = match module_format(Path::new(fetched.final_url.path())) {
            Ok(format) => format,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        let code = match String::from_utf8(fetched.body) {
            Ok(code) => code,
            Err(_) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: the module is not valid UTF-8"
                ))));
            }
        };
        let source = match format {
            ModuleFormat::JavaScript => ModuleSourceCode::String(code.into()),
            ModuleFormat::TypeScript => {
                match typescript::strip(&diagnostic_url(&fetched.final_url), code) {
                    Ok(code) => ModuleSourceCode::String(code.into()),
                    Err(reason) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: {reason}"
                        ))));
                    }
                }
            }
        };
        if let Err(reason) = self.observe_final_url(module_specifier, &fetched.final_url) {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: {reason}"
            ))));
        }
        ModuleLoadResponse::Sync(Ok(ModuleSource::new_with_redirect(
            ModuleType::JavaScript,
            source,
            module_specifier,
            &fetched.final_url,
            None,
        )))
    }

    fn load_remote_attribute(
        &self,
        module_specifier: &Url,
        requested: &RequestedModuleType,
    ) -> ModuleLoadResponse {
        let display = display_url(module_specifier);
        let crate::import_with::RequestedAttr::Typed(kind) =
            crate::import_with::requested_attr(requested)
        else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: {}",
                crate::import_with::unsupported_type_reason("unknown")
            ))));
        };
        let Some(remote) = &self.remote else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: remote module loading is disabled"
            ))));
        };
        if let Err(reason) = validate_url(module_specifier) {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: {reason}"
            ))));
        }
        let fetched = match remote.fetch(module_specifier) {
            Ok(fetched) => fetched,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        if let Err(reason) = self.observe_final_url(module_specifier, &fetched.final_url) {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: {reason}"
            ))));
        }
        match crate::import_with::attribute_module_source_redirect(
            module_specifier,
            Some(&fetched.final_url),
            kind,
            fetched.body,
            fetched.content_type.as_deref(),
            fetched.final_url.path(),
        ) {
            Ok(source) => ModuleLoadResponse::Sync(Ok(source)),
            Err(reason) => ModuleLoadResponse::Sync(Err(if reason.starts_with("SyntaxError") {
                JsErrorBox::new("SyntaxError", format!("cannot load {display}: {reason}"))
            } else {
                JsErrorBox::type_error(format!("cannot load {display}: {reason}"))
            })),
        }
    }

    #[cfg(feature = "npm")]
    fn resolve_github_package(
        &self,
        package: &GithubPackageSpecifier,
        subpath: Option<&str>,
        referrer: &str,
    ) -> ModuleResolveResponse {
        let manifest_root = self.npm.manifest_root();
        let allow_fetch = self.remote.is_some() && self.npm.github_fetch_allowed();
        match crate::github_pkg_loader::resolve_package(
            package,
            subpath,
            manifest_root,
            referrer,
            self.npm.cache_root(),
            self.remote.as_ref(),
            allow_fetch,
        ) {
            Ok(url) => Ok(url),
            Err(reason) => Err(JsErrorBox::generic(with_referrer(
                format!(
                    "cannot resolve `{}`: {reason}",
                    display_specifier(package.canonical())
                ),
                referrer,
            ))),
        }
    }

    #[cfg(feature = "npm")]
    fn resolve_from_github_pkg(&self, specifier: &str, referrer: &str) -> ModuleResolveResponse {
        if is_user_github_pkg(specifier) {
            return Err(JsErrorBox::generic(with_referrer(
                "a GitHub package import cannot leave the locked package".to_owned(),
                referrer,
            )));
        }
        let classified = match crate::github_pkg_loader::classify_import(
            specifier,
            referrer,
            self.npm.manifest_root(),
        ) {
            Ok(classified) => classified,
            Err(reason) => return Err(JsErrorBox::generic(with_referrer(reason, referrer))),
        };
        match classified {
            vaeljs_npm::GithubPkgImport::Relative(raw) => Url::parse(&raw)
                .map_err(|err| JsErrorBox::generic(with_referrer(err.to_string(), referrer))),
            vaeljs_npm::GithubPkgImport::Node(node_spec) => {
                #[cfg(feature = "node-compat")]
                if self.node_compat
                    && let Some(canonical) = crate::node_compat::resolve_specifier(&node_spec)
                {
                    if self.is_blocked_builtin(canonical) {
                        return Err(JsErrorBox::generic(with_referrer(
                            format!(
                                "cannot resolve `{}`: built-in module is disabled",
                                display_specifier(&node_spec)
                            ),
                            referrer,
                        )));
                    }
                    return builtin_url(canonical);
                }
                Err(JsErrorBox::generic(with_referrer(
                    format!(
                        "cannot resolve `{}`: {}",
                        display_specifier(&node_spec),
                        self.node_unsupported_reason()
                    ),
                    referrer,
                )))
            }
            vaeljs_npm::GithubPkgImport::Npm {
                package_key,
                subpath,
            } => {
                let Some(lock_dir) = self.npm.manifest_root() else {
                    return Err(JsErrorBox::generic(with_referrer(
                        "a GitHub package import cannot leave the locked package".to_owned(),
                        referrer,
                    )));
                };
                self.npm
                    .resolve_pinned_npm_key(&package_key, subpath.as_deref(), lock_dir)
                    .map_err(|reason| JsErrorBox::generic(with_referrer(reason, referrer)))
            }
        }
    }

    #[cfg(feature = "npm")]
    fn load_github_pkg(&self, module_specifier: &Url) -> ModuleLoadResponse {
        let display = display_url(module_specifier);
        let Some(cache_root) = self.npm.cache_root() else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: no CAS cache directory is configured"
            ))));
        };
        let loaded = match crate::github_pkg_loader::load_verified(
            module_specifier,
            cache_root,
            self.npm.manifest_root(),
        ) {
            Ok(loaded) => loaded,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        let (bytes, format) = loaded;
        let source = match format {
            ModuleFormat::JavaScript => ModuleSourceCode::Bytes(bytes.into_boxed_slice().into()),
            ModuleFormat::TypeScript => {
                let code = match String::from_utf8(bytes) {
                    Ok(code) => code,
                    Err(_) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: the module is not valid UTF-8"
                        ))));
                    }
                };
                match typescript::strip(module_specifier, code) {
                    Ok(stripped) => ModuleSourceCode::String(stripped.into()),
                    Err(reason) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: {reason}"
                        ))));
                    }
                }
            }
        };
        ModuleLoadResponse::Sync(Ok(ModuleSource::new(
            ModuleType::JavaScript,
            source,
            module_specifier,
            None,
        )))
    }

    #[cfg(feature = "npm")]
    fn load_npm_attribute(
        &self,
        module_specifier: &Url,
        requested: &RequestedModuleType,
    ) -> ModuleLoadResponse {
        let display = display_url(module_specifier);
        let crate::import_with::RequestedAttr::Typed(kind) =
            crate::import_with::requested_attr(requested)
        else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: {}",
                crate::import_with::unsupported_type_reason("unknown")
            ))));
        };
        let mut file_url = module_specifier.clone();
        if file_url.query() == Some(vaeljs_npm::resolver::JSON_ROOT_FACADE_QUERY) {
            file_url.set_query(None);
        }
        let bytes = match self.npm.read_pinned_bytes(&file_url) {
            Ok(bytes) => bytes,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        attribute_response(
            module_specifier,
            kind,
            bytes,
            None,
            module_specifier.path(),
            &display,
        )
    }

    #[cfg(feature = "npm")]
    fn load_github_attribute(
        &self,
        module_specifier: &Url,
        requested: &RequestedModuleType,
    ) -> ModuleLoadResponse {
        let display = display_url(module_specifier);
        let crate::import_with::RequestedAttr::Typed(kind) =
            crate::import_with::requested_attr(requested)
        else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(format!(
                "cannot load {display}: {}",
                crate::import_with::unsupported_type_reason("unknown")
            ))));
        };
        let Some(cache_root) = self.npm.cache_root() else {
            return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                "cannot load {display}: no CAS cache directory is configured"
            ))));
        };
        let bytes = match crate::github_pkg_loader::read_verified_bytes(
            module_specifier,
            cache_root,
            self.npm.manifest_root(),
        ) {
            Ok(bytes) => bytes,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        let path = vaeljs_npm::parse_github_pkg_url(module_specifier.as_str())
            .map(|parsed| parsed.path)
            .unwrap_or_else(|_| module_specifier.path().to_owned());
        attribute_response(module_specifier, kind, bytes, None, &path, &display)
    }

    #[cfg(feature = "npm")]
    fn load_npm(&self, module_specifier: &Url) -> ModuleLoadResponse {
        let display = display_url(module_specifier);
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if self.npm.npm_cjs() {
            return self.load_npm_cjs(module_specifier);
        }
        let loaded = match self.npm.load_module(module_specifier) {
            Ok(loaded) => loaded,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        let source = match loaded.format {
            ModuleFormat::JavaScript => {
                ModuleSourceCode::Bytes(loaded.bytes.into_boxed_slice().into())
            }
            ModuleFormat::TypeScript => {
                let code = match String::from_utf8(loaded.bytes) {
                    Ok(code) => code,
                    Err(_) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: the module is not valid UTF-8"
                        ))));
                    }
                };
                match typescript::strip(module_specifier, code) {
                    Ok(stripped) => ModuleSourceCode::String(stripped.into()),
                    Err(reason) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: {reason}"
                        ))));
                    }
                }
            }
        };
        ModuleLoadResponse::Sync(Ok(ModuleSource::new(
            ModuleType::JavaScript,
            source,
            module_specifier,
            None,
        )))
    }

    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    fn load_npm_cjs(&self, module_specifier: &Url) -> ModuleLoadResponse {
        let display = display_url(module_specifier);
        if module_specifier.query() == Some(vaeljs_npm::resolver::JSON_ROOT_FACADE_QUERY) {
            let mut file_url = module_specifier.clone();
            file_url.set_query(None);
            if let Some(minted) = self.cjs_minted.borrow().as_ref() {
                let mut minted = minted.borrow_mut();
                minted.insert(module_specifier.as_str().to_owned());
                minted.insert(file_url.as_str().to_owned());
            }
            let source = vaeljs_module_policy::render_cjs_facade(file_url.as_str(), &[]);
            return ModuleLoadResponse::Sync(Ok(ModuleSource::new(
                ModuleType::JavaScript,
                ModuleSourceCode::String(source.into()),
                module_specifier,
                None,
            )));
        }
        let (file, bytes) = match self.npm.load_classified(module_specifier) {
            Ok(loaded) => loaded,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        let discovery_budget = vaeljs_npm::CjsDiscoveryBudget::default();
        let discovery_files = std::cell::RefCell::new(std::collections::HashMap::new());
        let mut resolve = |parent: &str, spec: &str| {
            crate::npm_cjs::cjs_reexport_resolve(
                &self.npm,
                &discovery_files,
                parent,
                spec,
                &discovery_budget,
            )
        };
        let mut read =
            |key: &str| crate::npm_cjs::cjs_reexport_read(&self.npm, &discovery_files, key);
        let follow = crate::npm_cjs::CjsReexportFollow {
            resolve: &mut resolve,
            read: &mut read,
        };
        let prepared = match crate::npm_cjs::source_for_kind(
            module_specifier.as_str(),
            bytes,
            &file,
            follow,
        ) {
            Ok(prepared) => prepared,
            Err(reason) => {
                return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                    "cannot load {display}: {reason}"
                ))));
            }
        };
        let source = match prepared {
            crate::npm_cjs::NpmBytes::JavaScript(bytes) => {
                ModuleSourceCode::Bytes(bytes.into_boxed_slice().into())
            }
            crate::npm_cjs::NpmBytes::Facade(code) => {
                if let Some(minted) = self.cjs_minted.borrow().as_ref() {
                    minted
                        .borrow_mut()
                        .insert(module_specifier.as_str().to_owned());
                }
                ModuleSourceCode::String(code.into())
            }
            crate::npm_cjs::NpmBytes::TypeScript(bytes) => {
                let code = match String::from_utf8(bytes) {
                    Ok(code) => code,
                    Err(_) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: the module is not valid UTF-8"
                        ))));
                    }
                };
                match typescript::strip(module_specifier, code) {
                    Ok(stripped) => ModuleSourceCode::String(stripped.into()),
                    Err(reason) => {
                        return ModuleLoadResponse::Sync(Err(JsErrorBox::generic(format!(
                            "cannot load {display}: {reason}"
                        ))));
                    }
                }
            }
        };
        ModuleLoadResponse::Sync(Ok(ModuleSource::new(
            ModuleType::JavaScript,
            source,
            module_specifier,
            None,
        )))
    }
}

/// Resolves a built-in specifier whose scheme differs only in ASCII case.
///
/// Only the `vael` scheme is case-insensitive; the path is matched byte for
/// byte against the registry. The specifier is split directly instead of passed
/// through [`Url::parse`], because the URL parser trims leading and trailing C0
/// controls and spaces and removes embedded tab, line feed, and carriage return
/// characters. Accepting those transformations would make a malformed spelling
/// such as `vael:ch\nars` reach `vael:chars`.
///
/// The path must contain no ASCII space or control character at all. Registry
/// names never do, so this rejects the trimmed forms even if one were added
/// later. Query and fragment text stays part of the path and cannot match.
fn case_insensitive_builtin(specifier: &str) -> Option<&'static str> {
    let (scheme, path) = specifier.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("vael") {
        return None;
    }
    if path
        .chars()
        .any(|character| character == ' ' || character.is_ascii_control())
    {
        return None;
    }
    builtins::resolve_name(path)
}

/// Resolves a built-in specifier to its canonical URL.
///
/// The canonical specifiers are compile-time constants, so a parse failure means
/// the constant is malformed rather than that the importer wrote something bad.
fn builtin_url(canonical: &'static str) -> ModuleResolveResponse {
    Url::parse(canonical).map_err(|error| {
        JsErrorBox::generic(format!(
            "cannot resolve built-in module `{canonical}`: {error}"
        ))
    })
}

fn dynamic_builtin_url(canonical: &str) -> ModuleResolveResponse {
    Url::parse(canonical).map_err(|error| {
        JsErrorBox::generic(format!("cannot resolve host module `{canonical}`: {error}"))
    })
}

fn is_native_host_scheme_ci(specifier: &str) -> bool {
    const PREFIX: &str = vaeljs_module_policy::host::NATIVE_HOST_SCHEME_PREFIX;
    specifier
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

impl FileModuleLoader {
    fn node_unsupported_reason(&self) -> String {
        if !cfg!(feature = "node-compat") {
            "Node.js built-in modules are not implemented".to_string()
        } else if !self.node_compat {
            "Node.js built-in modules are disabled (--no-node-compat)".to_string()
        } else {
            "Node.js built-in modules are not implemented for this specifier".to_string()
        }
    }

    fn unsupported_specifier(&self, specifier: &str, referrer: &str) -> Option<String> {
        if let Ok(url) = Url::parse(specifier) {
            return match url.scheme() {
                "file" => None,
                _ => Some(with_referrer(self.unsupported_scheme(&url), referrer)),
            };
        }

        if is_path_specifier(specifier) {
            return None;
        }

        if builtins::is_registry_name(specifier) {
            return Some(with_referrer(
                format!(
                    "cannot resolve `{}`: Vael built-in modules must be imported by their canonical `vael:` specifier; use `vael:{}`. Bare module specifiers are not implemented (built-in modules: {})",
                    display_specifier(specifier),
                    specifier,
                    builtins::implemented_specifiers()
                ),
                referrer,
            ));
        }

        Some(with_referrer(
            format!(
                "cannot resolve `{}`: bare module specifiers are not implemented; use a relative or absolute file path (built-in modules: {})",
                display_specifier(specifier),
                builtins::implemented_specifiers()
            ),
            referrer,
        ))
    }

    fn unsupported_scheme(&self, url: &Url) -> String {
        if !url.username().is_empty() || url.password().is_some() {
            return "cannot resolve a URL with a username or password; credentials are not supported"
                .to_string();
        }
        let specifier = display_url(url);
        let reason = match url.scheme() {
            "vael" => {
                let name = url.path();
                if name.is_empty() {
                    format!(
                        "a vael: specifier must name a module; vaeljs implements {}",
                        builtins::implemented_specifiers()
                    )
                } else if builtins::resolve_name(name).is_some() {
                    format!(
                        "the specifier must be exactly `vael:{name}`, with no query or fragment"
                    )
                } else {
                    format!(
                        "vael module `{name}` is not implemented; vaeljs implements {}",
                        builtins::implemented_specifiers()
                    )
                }
            }
            "node" => self.node_unsupported_reason(),
            "npm" => {
                #[cfg(feature = "npm")]
                {
                    "npm: modules are only allowed from local modules when npm resolution is enabled"
                        .to_string()
                }
                #[cfg(not(feature = "npm"))]
                {
                    "npm: modules are not implemented".to_string()
                }
            }
            "jsr" => missing_jsr_pin_message(),
            "http" => "only https: module URLs are supported, not http:".to_string(),
            "https" => {
                "remote module loading is disabled; create the Runtime with Runtime::with_remote"
                    .to_string()
            }
            "data" | "blob" => "data: and blob: modules are not implemented".to_string(),
            scheme if scheme.len() == 1 && scheme.as_bytes()[0].is_ascii_alphabetic() => {
                return format!(
                    "cannot resolve `{specifier}`: Windows drive paths must be written as file: URLs"
                );
            }
            scheme => {
                return format!(
                    "cannot resolve `{specifier}`: unsupported URL scheme `{scheme}`; only file: URLs are supported"
                );
            }
        };
        format!("cannot resolve `{specifier}`: {reason}")
    }
}

/// Returns whether `referrer` is a local `file:` URL.
fn is_file_referrer(referrer: &str) -> bool {
    Url::parse(referrer).is_ok_and(|url| url.scheme() == "file")
}

#[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
fn is_untrusted_eval_referrer(referrer: &str) -> bool {
    matches!(referrer, "" | "undefined" | "<input>" | "eval_script")
        || referrer.starts_with("<vaeljs:")
}

/// `vael:*`, `file:`, and `http(s):` are outside a `require(esm)` graph.
#[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
fn is_refused_require_esm_specifier(specifier: &str) -> bool {
    let scheme = specifier.split_once(':').map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| {
        scheme.eq_ignore_ascii_case("vael")
            || scheme.eq_ignore_ascii_case("file")
            || scheme.eq_ignore_ascii_case("https")
            || scheme.eq_ignore_ascii_case("http")
    }) || builtins::resolve(specifier).is_some()
        || case_insensitive_builtin(specifier).is_some()
}

/// Returns whether `referrer` is a resolved virtual `npm://` URL.
#[cfg(feature = "npm")]
fn is_npm_referrer(referrer: &str) -> bool {
    Url::parse(referrer).is_ok_and(|url| url.scheme() == "npm")
}

#[cfg(feature = "npm")]
fn is_github_pkg_referrer(referrer: &str) -> bool {
    Url::parse(referrer).is_ok_and(|url| url.scheme() == "github-pkg")
}

fn is_user_github_pkg(specifier: &str) -> bool {
    specifier
        .get(..11)
        .is_some_and(|head| head.eq_ignore_ascii_case("github-pkg:"))
}

/// Returns whether `specifier` begins with `node:` (ASCII case-insensitive).
fn is_node_scheme_ci(specifier: &str) -> bool {
    specifier
        .get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("node:"))
}

/// Returns whether `specifier` begins with `npm:` (ASCII case-insensitive).
#[cfg(all(feature = "npm", feature = "node-compat"))]
fn is_bare_node_candidate(specifier: &str) -> bool {
    !specifier.is_empty()
        && !specifier.starts_with('.')
        && !specifier.starts_with('/')
        && !specifier.starts_with('#')
        && !specifier.contains(':')
        && !specifier.contains('\\')
}

#[cfg(all(feature = "npm", feature = "node-compat"))]
use vaeljs_node_core::canonical::is_known_bare_node_module;

fn is_npm_scheme_ci(specifier: &str) -> bool {
    specifier
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("npm:"))
}

/// Returns whether a specifier is a URL path that resolves against a remote
/// module's URL.
///
/// Only forward-slash forms are accepted. A backslash is a Windows path
/// separator, not a URL separator, and a remote module has no local filesystem
/// base for it.
fn is_relative_path(specifier: &str) -> bool {
    specifier.starts_with('/') || specifier.starts_with("./") || specifier.starts_with("../")
}

/// Formats a specifier for an error without credentials, a query, or a
/// fragment.
///
/// A query can carry a signed token, so only the URL's origin and path (or a
/// bare specifier's name) reach a message.
fn display_specifier(specifier: &str) -> String {
    match Url::parse(specifier) {
        Ok(url) => display_url(&url),
        Err(_) => specifier
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .to_string(),
    }
}

/// Formats a referrer for an error with the same redaction as a specifier.
fn display_referrer(referrer: &str) -> String {
    match Url::parse(referrer) {
        Ok(url) => display_url(&url),
        Err(_) => "<referrer>".to_string(),
    }
}

fn missing_jsr_pin_message() -> String {
    "not in vael.lock; run vjs install or pass --allow-remote. jsr: modules require remote module loading"
        .to_owned()
}

#[cfg(feature = "npm")]
fn missing_pin_error(specifier: &str, referrer: &str) -> JsErrorBox {
    JsErrorBox::generic(with_referrer(
        format!(
            "cannot resolve `{}`: {}",
            display_specifier(specifier),
            missing_jsr_pin_message()
        ),
        referrer,
    ))
}

fn with_referrer(message: String, referrer: &str) -> String {
    if referrer.is_empty() {
        message
    } else {
        format!("{message} (imported from {})", display_referrer(referrer))
    }
}
