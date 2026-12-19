//! Module resolution and loading for local ECMAScript/TypeScript files,
//! shared `vael:`/`node:` built-ins, optional `vael.jsonc` import maps,
//! optional `https:`/`gh:`/`jsr:` remote modules, and optional `npm:` packages.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rquickjs::{
    Ctx, Error, JsLifetime, Module, Result, TypedArray,
    loader::{ImportAttributes, Loader, Resolver},
    module::{Declarations, Declared, Exports, ModuleDef},
};
use url::Url;
#[cfg(feature = "manifest")]
use vaeljs_manifest::{ImportResolver, NormalizedSpecifier, ResolvedImport};
use vaeljs_module_policy::host::HostModule;
use vaeljs_module_policy::{ModuleFormat, is_path_specifier, module_format};
#[cfg(feature = "remote")]
use vaeljs_remote::{display_url, github_url};

use crate::host_bridge::{NATIVE_HOST_OPS_SPECIFIER, generate_native_module_source};

#[cfg(feature = "npm")]
use crate::npm_loader::{NpmLoader, NpmReferrerAction, ProjectTarget};
#[cfg(feature = "remote")]
use crate::remote_loader::RemoteState;

const BARE_SPECIFIER_REASON: &str = "bare module specifiers are not implemented in vaeljs-lite; use a relative path, an absolute path, or a file: URL";

/// Classifies a QuickJS import-attribute bag.
///
/// An empty bag is no type. Unknown keys and unknown `type` values fail closed.
fn classify_import_attributes(
    base: &str,
    name: &str,
    attributes: Option<&ImportAttributes<'_>>,
) -> Result<Option<vaeljs_module_policy::import_attr::ImportAttrKind>> {
    let Some(attributes) = attributes else {
        return Ok(None);
    };
    let mut pairs = Vec::new();
    for key in attributes.keys() {
        let key = key.map_err(|error| {
            Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                error.to_string(),
            )
        })?;
        let value = attributes.get(&key).map_err(|error| {
            Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                error.to_string(),
            )
        })?;
        let Some(value) = value else {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                format!(
                    "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED: import attribute `{key}` is not a string"
                ),
            ));
        };
        pairs.push((key, value));
    }
    if pairs.is_empty() {
        return Ok(None);
    }
    let borrowed: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    vaeljs_module_policy::import_attr::validate_attributes(borrowed).map_err(|error| {
        Error::new_resolving_message(
            display_referrer(base),
            display_specifier(name),
            error.message,
        )
    })
}

fn attribute_resolve_error(base: &str, name: &str, message: String) -> Error {
    Error::new_resolving_message(display_referrer(base), display_specifier(name), message)
}

/// Sets `import.meta.url` on a newly declared QuickJS module.
pub(crate) fn set_import_meta_url(
    module: &Module<'_, Declared>,
    meta_url: &str,
) -> rquickjs::Result<()> {
    let meta = module.meta()?;
    meta.set("url", meta_url)?;
    Ok(())
}

/// Converts a host filesystem path to a `file:` URL where supported by `url`.
#[cfg_attr(not(feature = "typescript"), allow(dead_code))]
pub(super) fn path_to_file_url(path: impl AsRef<Path>) -> std::result::Result<Url, ()> {
    #[cfg(any(unix, windows, target_os = "redox", target_os = "wasi"))]
    {
        Url::from_file_path(path)
    }
    #[cfg(not(any(unix, windows, target_os = "redox", target_os = "wasi")))]
    {
        let _ = path;
        Err(())
    }
}

/// Converts a `file:` URL to a host filesystem path where supported by `url`.
pub(super) fn file_url_to_path(url: &Url) -> std::result::Result<PathBuf, ()> {
    #[cfg(any(unix, windows, target_os = "redox", target_os = "wasi"))]
    {
        url.to_file_path()
    }
    #[cfg(not(any(unix, windows, target_os = "redox", target_os = "wasi")))]
    {
        let _ = url;
        Err(())
    }
}

/// Builds a canonical `file:///...` URL for a normalized virtual POSIX path,
/// percent-encoding special characters such as `?`, `#`, and spaces into path
/// segments rather than interpreting them as query/fragment/scheme delimiters.
#[cfg(feature = "virtual-fs")]
pub(super) fn virtual_file_url(normalized_path: &str) -> Option<Url> {
    let mut url = Url::parse("file:///").ok()?;
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.clear();
        for seg in normalized_path.trim_start_matches('/').split('/') {
            segments.push(seg);
        }
    }
    Some(url)
}

#[cfg(feature = "virtual-fs")]
fn decode_virtual_file_url(url: &Url) -> std::result::Result<String, &'static str> {
    if url.host_str().is_some_and(|host| !host.is_empty()) {
        return Err("file: URL in virtual filesystem must not specify a host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("file: URL in virtual filesystem must not contain credentials");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("file: URL in virtual filesystem must not contain query or fragment");
    }
    let raw = url.path().as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let Some(&hi) = raw.get(i + 1) else {
                return Err("file: URL contains an incomplete percent-encoding");
            };
            let Some(&lo) = raw.get(i + 2) else {
                return Err("file: URL contains an incomplete percent-encoding");
            };
            let hex_val = |c: u8| -> Option<u8> {
                match c {
                    b'0'..=b'9' => Some(c - b'0'),
                    b'a'..=b'f' => Some(c - b'a' + 10),
                    b'A'..=b'F' => Some(c - b'A' + 10),
                    _ => None,
                }
            };
            let (Some(h), Some(l)) = (hex_val(hi), hex_val(lo)) else {
                return Err("file: URL contains an invalid percent-encoding");
            };
            let decoded = (h << 4) | l;
            if decoded == 0 {
                return Err("file: URL must not contain NUL bytes");
            }
            bytes.push(decoded);
            i += 3;
        } else {
            if raw[i] == 0 {
                return Err("file: URL must not contain NUL bytes");
            }
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).map_err(|_| "file: URL path is not valid UTF-8")
}

/// Computes the `import.meta.url` string for a local module identity.
pub(super) fn local_meta_url(name: &str) -> String {
    if (is_windows_drive_path(name) || Path::new(name).is_absolute())
        && let Ok(url) = path_to_file_url(name)
    {
        return url.to_string();
    }
    #[cfg(feature = "virtual-fs")]
    if name.starts_with('/')
        && let Some(url) = virtual_file_url(name)
    {
        return url.to_string();
    }
    name.to_owned()
}

/// Resolves a canonical `vael:` built-in specifier, matching the `vael` scheme
/// ASCII-case-insensitively (`VAEL:os` -> `vael:os`) while rejecting whitespace
/// or control characters in the module name.
pub(super) fn resolve_vael_builtin(name: &str) -> Option<&'static str> {
    if let Some(canonical) = exact_vael_builtin(name) {
        return Some(canonical);
    }
    let (scheme, path) = name.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("vael") {
        return None;
    }
    if path
        .chars()
        .any(|character| character == ' ' || character.is_ascii_control())
    {
        return None;
    }
    let normalized = format!("vael:{path}");
    exact_vael_builtin(&normalized)
}

fn exact_vael_builtin(name: &str) -> Option<&'static str> {
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::stdio::SPECIFIER {
        return Some(vaeljs_builtins::stdio::SPECIFIER);
    }
    #[cfg(feature = "vael-archive")]
    if name == crate::archive::SPECIFIER {
        return Some(crate::archive::SPECIFIER);
    }
    #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
    if name == crate::s3::SPECIFIER {
        return Some(crate::s3::SPECIFIER);
    }
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    if name == crate::keepass::SPECIFIER {
        return Some(crate::keepass::SPECIFIER);
    }
    #[cfg(feature = "vael-crypto")]
    if name == crate::crypto::SPECIFIER {
        return Some(crate::crypto::SPECIFIER);
    }
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::db::SPECIFIER {
        return Some(vaeljs_builtins::db::SPECIFIER);
    }
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::db::MIGRATE_SPECIFIER {
        return Some(vaeljs_builtins::db::MIGRATE_SPECIFIER);
    }
    #[cfg(feature = "vael-config")]
    if name == crate::config::SPECIFIER {
        return Some(crate::config::SPECIFIER);
    }
    #[cfg(feature = "vael-config")]
    if name == crate::config::DOTENV_SPECIFIER {
        return Some(crate::config::DOTENV_SPECIFIER);
    }
    #[cfg(feature = "vael-config")]
    if name == crate::config::ENV_SPECIFIER {
        return Some(crate::config::ENV_SPECIFIER);
    }
    #[cfg(feature = "vael-config")]
    if name == crate::config::JSON_SPECIFIER {
        return Some(crate::config::JSON_SPECIFIER);
    }
    #[cfg(feature = "vael-config")]
    if name == crate::config::JSONC_SPECIFIER {
        return Some(crate::config::JSONC_SPECIFIER);
    }
    #[cfg(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    ))]
    if name == crate::config::KEEPASS_SPECIFIER {
        return Some(crate::config::KEEPASS_SPECIFIER);
    }
    #[cfg(feature = "vael-config")]
    if name == crate::config::MAP_SPECIFIER {
        return Some(crate::config::MAP_SPECIFIER);
    }
    #[cfg(feature = "vael-config")]
    if name == crate::config::TOML_SPECIFIER {
        return Some(crate::config::TOML_SPECIFIER);
    }
    #[cfg(feature = "vael-config")]
    if name == crate::config::YAML_SPECIFIER {
        return Some(crate::config::YAML_SPECIFIER);
    }
    #[cfg(feature = "vael-dotenv")]
    if name == crate::dotenv::SPECIFIER {
        return Some(crate::dotenv::SPECIFIER);
    }
    #[cfg(feature = "vael-env")]
    if name == crate::env::SPECIFIER {
        return Some(crate::env::SPECIFIER);
    }
    #[cfg(feature = "vael-exec")]
    if name == crate::exec::SPECIFIER {
        return Some(crate::exec::SPECIFIER);
    }
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    if name == crate::exec::SCRIPT_SPECIFIER {
        return Some(crate::exec::SCRIPT_SPECIFIER);
    }
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    if let Some(spec) = crate::exec::RUNNER_SPECIFIERS
        .iter()
        .find(|spec| **spec == name)
    {
        return Some(spec);
    }
    #[cfg(feature = "vael-fetch")]
    if name == crate::fetch::SPECIFIER {
        return Some(crate::fetch::SPECIFIER);
    }
    #[cfg(feature = "vael-fs")]
    if name == vaeljs_std::fs::SPECIFIER {
        return Some(vaeljs_std::fs::SPECIFIER);
    }
    #[cfg(feature = "vael-fs")]
    if name == crate::fs_acl::SPECIFIER {
        return Some(crate::fs_acl::SPECIFIER);
    }
    #[cfg(feature = "vael-html")]
    if name == crate::html::SPECIFIER {
        return Some(crate::html::SPECIFIER);
    }
    #[cfg(feature = "vael-os")]
    if name == crate::os::SPECIFIER {
        return Some(crate::os::SPECIFIER);
    }
    #[cfg(feature = "vael-os")]
    if name == crate::os::DIRS_SPECIFIER {
        return Some(crate::os::DIRS_SPECIFIER);
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == crate::os::RELEASE_SPECIFIER {
        return Some(crate::os::RELEASE_SPECIFIER);
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == crate::os::USER_SPECIFIER {
        return Some(crate::os::USER_SPECIFIER);
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == crate::os::SIGNALS_SPECIFIER {
        return Some(crate::os::SIGNALS_SPECIFIER);
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == crate::os::SYSINFO_SPECIFIER {
        return Some(crate::os::SYSINFO_SPECIFIER);
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == crate::os::PROC_SPECIFIER {
        return Some(crate::os::PROC_SPECIFIER);
    }
    #[cfg(all(feature = "vael-ssh", not(target_arch = "wasm32")))]
    if name == vaeljs_std::ssh::SPECIFIER {
        return Some(vaeljs_std::ssh::SPECIFIER);
    }
    #[cfg(feature = "vael-template")]
    if name == crate::template::SPECIFIER {
        return Some(crate::template::SPECIFIER);
    }
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    if name == crate::platform_os::darwin_plist::PLIST_SPECIFIER {
        return Some(crate::platform_os::darwin_plist::PLIST_SPECIFIER);
    }
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if name == crate::platform_os::darwin::KEYCHAIN_SPECIFIER {
        return Some(crate::platform_os::darwin::KEYCHAIN_SPECIFIER);
    }
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if name == crate::platform_os::darwin::LAUNCHD_SPECIFIER {
        return Some(crate::platform_os::darwin::LAUNCHD_SPECIFIER);
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if name == crate::platform_os::freebsd::JAILS_SPECIFIER {
        return Some(crate::platform_os::freebsd::JAILS_SPECIFIER);
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if name == crate::platform_os::freebsd::RC_SPECIFIER {
        return Some(crate::platform_os::freebsd::RC_SPECIFIER);
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == crate::platform_os::linux::KEYRING_SPECIFIER {
        return Some(crate::platform_os::linux::KEYRING_SPECIFIER);
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == crate::platform_os::linux::LIBSECRET_SPECIFIER {
        return Some(crate::platform_os::linux::LIBSECRET_SPECIFIER);
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == crate::platform_os::linux::MOUNTS_SPECIFIER {
        return Some(crate::platform_os::linux::MOUNTS_SPECIFIER);
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == crate::platform_os::linux::SYSTEMD_SPECIFIER {
        return Some(crate::platform_os::linux::SYSTEMD_SPECIFIER);
    }
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    if name == crate::platform_os::os_facades::KEYRING_SPECIFIER {
        return Some(crate::platform_os::os_facades::KEYRING_SPECIFIER);
    }
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    if name == crate::platform_os::os_facades::SERVICE_SPECIFIER {
        return Some(crate::platform_os::os_facades::SERVICE_SPECIFIER);
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == crate::platform_os::unix::RLIMIT_SPECIFIER {
        return Some(crate::platform_os::unix::RLIMIT_SPECIFIER);
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == crate::platform_os::unix::SIGNALS_SPECIFIER {
        return Some(crate::platform_os::unix::SIGNALS_SPECIFIER);
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == crate::platform_os::unix::USER_SPECIFIER {
        return Some(crate::platform_os::unix::USER_SPECIFIER);
    }
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    if name == crate::win32::PE_SPECIFIER {
        return Some(crate::win32::PE_SPECIFIER);
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == crate::win32::ACCOUNTS_SPECIFIER {
        return Some(crate::win32::ACCOUNTS_SPECIFIER);
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == crate::win32::CRED_SPECIFIER {
        return Some(crate::win32::CRED_SPECIFIER);
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == crate::win32::ENV_SPECIFIER {
        return Some(crate::win32::ENV_SPECIFIER);
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == crate::win32::REGISTRY_SPECIFIER {
        return Some(crate::win32::REGISTRY_SPECIFIER);
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == crate::win32::SCHEDULER_SPECIFIER {
        return Some(crate::win32::SCHEDULER_SPECIFIER);
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == crate::win32::SERVICE_SPECIFIER {
        return Some(crate::win32::SERVICE_SPECIFIER);
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == crate::win32::SHORTCUT_SPECIFIER {
        return Some(crate::win32::SHORTCUT_SPECIFIER);
    }
    #[cfg(feature = "vael-log")]
    if name == vaeljs_builtins::telemetry::LOG_SPECIFIER {
        return Some(vaeljs_builtins::telemetry::LOG_SPECIFIER);
    }
    #[cfg(feature = "vael-log")]
    if name == vaeljs_builtins::telemetry::LOG_JSON_SPECIFIER {
        return Some(vaeljs_builtins::telemetry::LOG_JSON_SPECIFIER);
    }
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::telemetry::LOG_FILE_SPECIFIER {
        return Some(vaeljs_builtins::telemetry::LOG_FILE_SPECIFIER);
    }
    #[cfg(feature = "vael-trace")]
    if name == vaeljs_builtins::telemetry::TRACE_SPECIFIER {
        return Some(vaeljs_builtins::telemetry::TRACE_SPECIFIER);
    }
    #[cfg(feature = "vael-metrics")]
    if name == vaeljs_builtins::telemetry::METRICS_SPECIFIER {
        return Some(vaeljs_builtins::telemetry::METRICS_SPECIFIER);
    }
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::telemetry::OTEL_SPECIFIER {
        return Some(vaeljs_builtins::telemetry::OTEL_SPECIFIER);
    }
    #[cfg(any(
        feature = "vael-ansi",
        feature = "vael-assert",
        feature = "vael-chars",
        feature = "vael-concurrency",
        feature = "vael-console",
        feature = "vael-error",
        feature = "vael-fmt",
        feature = "vael-path",
        feature = "vael-resilience",
        feature = "vael-results",
        feature = "vael-slices",
        feature = "vael-strings",
        feature = "vael-test",
        feature = "vael-uuid"
    ))]
    if let Some(builtin) = vaeljs_builtins::module(name) {
        if matches!(
            builtin.specifier,
            "vael:log"
                | "vael:log/json"
                | "vael:log/file"
                | "vael:trace"
                | "vael:metrics"
                | "vael:otel"
        ) {
            return None;
        }
        return Some(builtin.specifier);
    }
    let _ = name;
    None
}

/// Precompiled descriptor for a single validated embedder [`HostModule`].
#[derive(Clone)]
pub(super) struct HostModuleEntry {
    pub(super) specifier: String,
    pub(super) allow_override_builtin: bool,
    pub(super) native_specifier: String,
    pub(super) native_source: String,
    pub(super) wrapper_source: String,
}

/// Collection of validated embedder [`HostModule`]s served by [`FileResolver`]
/// and [`FileLoader`].
#[derive(Clone, Default)]
pub(super) struct HostModuleTable {
    entries: Rc<Vec<HostModuleEntry>>,
}

impl HostModuleTable {
    pub(super) fn from_modules(modules: &[HostModule]) -> Self {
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
        Self {
            entries: Rc::new(entries),
        }
    }

    pub(super) fn find_by_specifier(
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

    pub(super) fn find_native(&self, native_specifier: &str) -> Option<&HostModuleEntry> {
        self.entries
            .iter()
            .find(|entry| entry.native_specifier == native_specifier)
    }

    pub(super) fn has_specifier(&self, specifier: &str) -> bool {
        self.find_by_specifier(specifier, None).is_some()
    }

    pub(super) fn entries(&self) -> &[HostModuleEntry] {
        &self.entries
    }

    /// Returns canonical specifiers of host modules that overrode shipped
    /// built-ins (`allow_override_builtin == true`).
    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    pub(super) fn overridden_builtins(&self) -> Vec<String> {
        let mut out = Vec::new();
        for entry in self.entries.iter() {
            if !entry.allow_override_builtin {
                continue;
            }
            let canonical = if let Some(vael) = resolve_vael_builtin(&entry.specifier) {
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
}

/// Resolves relative paths, absolute paths, `file:` URLs, optional `vael.jsonc`
/// import-map/workspace entries, optional `https:`/`gh:`/`jsr:` remote modules,
/// optional `npm:`/`package.json` modules, embedder [`HostModule`]s, and shared
/// `vael:`/`node:` built-ins.
pub(super) struct FileResolver {
    #[cfg(feature = "manifest")]
    import_resolver: Option<ImportResolver>,
    #[cfg(feature = "remote")]
    remote: Option<Rc<RemoteState>>,
    #[cfg(feature = "npm")]
    npm: Rc<NpmLoader>,
    #[cfg(feature = "virtual-fs")]
    virtual_fs: Option<Rc<RefCell<crate::virtual_fs::VirtualFs>>>,
    node_compat: bool,
    bare_node_specifiers: bool,
    host_modules: HostModuleTable,
    blocked_builtins: HashSet<String>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    cjs_runtime_referrer: Rc<RefCell<Option<String>>>,
}

impl FileResolver {
    pub(super) fn new(
        #[cfg(feature = "manifest")] import_resolver: Option<ImportResolver>,
        #[cfg(feature = "remote")] remote: Option<Rc<RemoteState>>,
        #[cfg(feature = "npm")] npm: Rc<NpmLoader>,
        #[cfg(feature = "virtual-fs")] virtual_fs: Option<
            Rc<RefCell<crate::virtual_fs::VirtualFs>>,
        >,
        node_compat: bool,
        host_modules: HostModuleTable,
    ) -> Self {
        Self {
            #[cfg(feature = "manifest")]
            import_resolver,
            #[cfg(feature = "remote")]
            remote,
            #[cfg(feature = "npm")]
            npm,
            #[cfg(feature = "virtual-fs")]
            virtual_fs,
            node_compat,
            bare_node_specifiers: false,
            host_modules,
            blocked_builtins: HashSet::new(),
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            cjs_runtime_referrer: Rc::new(RefCell::new(None)),
        }
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(super) fn set_cjs_runtime_referrer(&mut self, referrer: Rc<RefCell<Option<String>>>) {
        self.cjs_runtime_referrer = referrer;
    }

    pub(super) fn with_bare_node_specifiers(mut self, enabled: bool) -> Self {
        self.bare_node_specifiers = enabled;
        self
    }

    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    pub(super) fn with_blocked_builtins(mut self, blocked: Vec<String>) -> Self {
        self.blocked_builtins = blocked.into_iter().collect();
        self
    }

    fn check_blocked_builtin(&self, base: &str, name: &str, canonical: &str) -> Result<()> {
        if vaeljs_module_policy::is_builtin_blocked(
            canonical,
            self.blocked_builtins.iter().map(String::as_str),
        ) {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                format!(
                    "cannot resolve `{}`: built-in module is disabled",
                    display_specifier(name)
                ),
            ));
        }
        Ok(())
    }

    #[cfg(feature = "manifest")]
    fn resolve_with_import_resolver(&self, base: &str, name: &str) -> Result<Option<String>> {
        let Some(resolver) = &self.import_resolver else {
            return Ok(None);
        };
        let resolved = resolver.resolve(name).map_err(|error| {
            Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                error.to_string(),
            )
        })?;
        match resolved {
            ResolvedImport::Builtin(_) | ResolvedImport::Unmapped => Ok(None),
            ResolvedImport::Local(path) => canonicalize_module_path(base, name, &path).map(Some),
            ResolvedImport::Specifier(normalized) => match normalized {
                NormalizedSpecifier::Path(_) => unreachable!("local paths map to Local"),
                NormalizedSpecifier::FileUrl(file_url) => {
                    let parsed = Url::parse(&file_url).map_err(|_| {
                        Error::new_resolving_message(
                            display_referrer(base),
                            display_specifier(name),
                            "invalid file: URL target",
                        )
                    })?;
                    let path = file_url_to_path(&parsed).map_err(|()| {
                        Error::new_resolving_message(
                            display_referrer(base),
                            display_specifier(name),
                            "file: URL does not name a local filesystem path",
                        )
                    })?;
                    canonicalize_module_path(base, name, &path).map(Some)
                }
                NormalizedSpecifier::Https(https_url) => {
                    self.resolve_https_target(base, name, &https_url).map(Some)
                }
                NormalizedSpecifier::GithubPackage(package) => {
                    #[cfg(feature = "npm")]
                    {
                        self.resolve_github_package(base, &package, None).map(Some)
                    }
                    #[cfg(not(feature = "npm"))]
                    {
                        let _ = package;
                        Err(Error::new_resolving_message(
                            display_referrer(base),
                            display_specifier(name),
                            "github package loading requires the npm feature",
                        ))
                    }
                }
                NormalizedSpecifier::Gh(gh) => self
                    .resolve_https_target(base, name, &gh.canonical())
                    .map(Some),
                NormalizedSpecifier::Jsr(jsr) => self
                    .resolve_jsr_target(base, name, &jsr.canonical())
                    .map(Some),
                NormalizedSpecifier::Npm(npm) => self
                    .resolve_npm_target(base, name, &npm.canonical())
                    .map(Some),
                NormalizedSpecifier::Node(node) => {
                    #[cfg(feature = "node-compat")]
                    if self.node_compat
                        && let Some(canonical) = crate::node_compat::resolve_specifier(&node)
                    {
                        self.check_blocked_builtin(base, name, canonical)?;
                        return Ok(Some(canonical.to_owned()));
                    }
                    let _ = &node;
                    Err(Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        node_unsupported_reason(self.node_compat),
                    ))
                }
                NormalizedSpecifier::Bare(_) => Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    BARE_SPECIFIER_REASON,
                )),
            },
        }
    }

    fn resolve_https_target(&self, base: &str, name: &str, url_str: &str) -> Result<String> {
        #[cfg(not(feature = "remote"))]
        {
            let _ = url_str;
            Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "remote module loading is not enabled in this build",
            ))
        }
        #[cfg(feature = "remote")]
        {
            let url = Url::parse(url_str).map_err(|error| {
                Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    error.to_string(),
                )
            })?;
            self.resolve_https_url(base, name, &url)
        }
    }

    #[cfg(feature = "remote")]
    fn resolve_https_url(&self, base: &str, name: &str, url: &Url) -> Result<String> {
        let Some(remote) = &self.remote else {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "remote module loading is disabled; create the Runtime with Runtime::with_remote to enable it",
            ));
        };
        remote.resolve_https(url).map_err(|reason| {
            Error::new_resolving_message(display_referrer(base), display_specifier(name), reason)
        })
    }

    fn resolve_jsr_target(&self, base: &str, name: &str, jsr_spec: &str) -> Result<String> {
        #[cfg(feature = "npm")]
        if let Some(resolved) = self.try_locked_jsr(base, name, jsr_spec)? {
            return Ok(resolved);
        }
        #[cfg(not(feature = "remote"))]
        {
            let _ = jsr_spec;
            Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "jsr: modules require remote module loading (feature `remote` is not enabled)",
            ))
        }
        #[cfg(feature = "remote")]
        {
            let Some(remote) = &self.remote else {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    "not in vael.lock; run vjs install or pass --allow-remote. jsr: modules require remote module loading",
                ));
            };
            remote.resolve_jsr(jsr_spec).map_err(|reason| {
                Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    format!("cannot resolve `{}`: {reason}", display_specifier(jsr_spec)),
                )
            })
        }
    }

    #[cfg(feature = "npm")]
    fn try_locked_jsr(&self, base: &str, name: &str, jsr_spec: &str) -> Result<Option<String>> {
        let lockfile = self.npm.lockfile_for_jsr(base).map_err(|reason| {
            Error::new_resolving_message(display_referrer(base), display_specifier(name), reason)
        })?;
        let Some(lockfile) = lockfile else {
            return Ok(None);
        };
        match vaeljs_npm::resolve_locked_specifier(&lockfile, jsr_spec) {
            Ok(module) => {
                self.npm.remember_locked_jsr(&module.canonical_url);
                Ok(Some(module.canonical_url))
            }
            Err(vaeljs_npm::LockedJsrError::MissingPin) => Ok(None),
            Err(error) => Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                error.to_string(),
            )),
        }
    }

    #[cfg(feature = "npm")]
    fn try_locked_jsr_child(&self, base: &str, name: &str) -> Result<Option<String>> {
        let lockfile = self.npm.lockfile_for_jsr(base).map_err(|reason| {
            Error::new_resolving_message(display_referrer(base), display_specifier(name), reason)
        })?;
        let Some(lockfile) = lockfile else {
            return Ok(None);
        };
        match vaeljs_npm::resolve_locked_import(&lockfile, base, name) {
            Ok(vaeljs_npm::LockedJsrImport::Jsr(module)) => {
                self.npm.remember_locked_jsr(&module.canonical_url);
                Ok(Some(module.canonical_url))
            }
            Ok(vaeljs_npm::LockedJsrImport::Npm(npm_spec)) => {
                if !self.npm.is_enabled() {
                    return Err(Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        "npm module resolution is disabled (--no-npm)",
                    ));
                }
                let Some(dir) = self.npm.jsr_project_dir() else {
                    return Ok(None);
                };
                let anchor = Url::from_file_path(dir.join("vael.jsonc"))
                    .unwrap_or_else(|_| Url::parse("file:///vael.jsonc").expect("static file URL"));
                self.npm
                    .resolve_npm_specifier(&npm_spec, anchor.as_str())
                    .map(|url| Some(url.to_string()))
                    .map_err(|reason| {
                        Error::new_resolving_message(
                            display_referrer(base),
                            display_specifier(name),
                            reason,
                        )
                    })
            }
            Ok(vaeljs_npm::LockedJsrImport::Node) => Ok(None),
            Err(vaeljs_npm::LockedJsrError::MissingPin) => Ok(None),
            Err(error) => Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                error.to_string(),
            )),
        }
    }

    fn resolve_npm_target(&self, base: &str, name: &str, npm_spec: &str) -> Result<String> {
        #[cfg(not(feature = "npm"))]
        {
            let _ = npm_spec;
            Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "npm: modules are not implemented",
            ))
        }
        #[cfg(feature = "npm")]
        {
            if !self.npm.is_enabled() {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    "npm module resolution is disabled (--no-npm)",
                ));
            }
            self.npm
                .resolve_npm_specifier(npm_spec, base)
                .map(|url| url.to_string())
                .map_err(|reason| {
                    Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        reason,
                    )
                })
        }
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    fn is_allowed_node_builtin_specifier(&self, specifier: &str) -> bool {
        self.node_compat && crate::node_compat::resolve_specifier(specifier).is_some()
    }

    #[cfg(feature = "npm")]
    fn resolve_from_npm_referrer(&self, base: &str, name: &str, confined: bool) -> Result<String> {
        let referrer_url = Url::parse(base).map_err(|error| {
            Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                error.to_string(),
            )
        })?;
        #[cfg(feature = "node-compat")]
        if self.node_compat
            && is_bare_node_candidate(name)
            && vaeljs_node_core::canonical::is_known_bare_node_module(name)
            && let Ok(false) = self.npm.referrer_declares_package(&referrer_url, name)
        {
            let node_spec = format!("node:{name}");
            if let Some(canonical) = crate::node_compat::resolve_specifier(&node_spec) {
                self.check_blocked_builtin(base, name, canonical)?;
                return Ok(canonical.to_owned());
            }
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                node_unsupported_reason(self.node_compat),
            ));
        }
        match self.npm.resolve_from_npm_referrer(&referrer_url, name) {
            Ok(NpmReferrerAction::ResolvedUrl(url)) => Ok(url.to_string()),
            Ok(NpmReferrerAction::DelegateVaelBuiltin(spec)) => {
                if confined {
                    return Err(Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        format!("require(esm) cannot load `{}`", display_specifier(&spec)),
                    ));
                }
                if let Some(entry) = self.host_modules.find_by_specifier(&spec, Some(true)) {
                    return Ok(entry.specifier.clone());
                }
                if let Some(canonical) = resolve_vael_builtin(&spec) {
                    self.check_blocked_builtin(base, name, canonical)?;
                    return Ok(canonical.to_owned());
                }
                if let Some(entry) = self.host_modules.find_by_specifier(&spec, Some(false)) {
                    return Ok(entry.specifier.clone());
                }
                Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    format!("cannot resolve `{}`", display_specifier(&spec)),
                ))
            }
            Ok(NpmReferrerAction::DelegateNodeBuiltin(node_spec)) => {
                #[cfg(feature = "node-compat")]
                if self.node_compat
                    && let Some(canonical) = crate::node_compat::resolve_specifier(&node_spec)
                {
                    self.check_blocked_builtin(base, name, canonical)?;
                    return Ok(canonical.to_owned());
                }
                #[cfg(not(feature = "node-compat"))]
                let _ = node_spec;
                Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    node_unsupported_reason(self.node_compat),
                ))
            }
            Err(reason) => Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                reason,
            )),
        }
    }

    #[cfg(feature = "npm")]
    fn resolve_github_package(
        &self,
        base: &str,
        package: &vaeljs_npm::GithubPackageSpecifier,
        subpath: Option<&str>,
    ) -> Result<String> {
        let allow_fetch = self.remote.as_ref().is_some() && self.npm.github_fetch_allowed();
        let client = self.remote.as_ref().map(|remote| remote.client());
        crate::github_pkg_loader::resolve_package(
            package,
            subpath,
            self.npm.manifest_root(),
            base,
            self.npm.cache_root(),
            client,
            allow_fetch,
        )
        .map(|url| url.to_string())
        .map_err(|reason| {
            Error::new_resolving_message(display_referrer(base), package.canonical(), reason)
        })
    }

    #[cfg(feature = "npm")]
    fn resolve_from_github_pkg(&self, base: &str, name: &str) -> Result<String> {
        if is_user_github_pkg(name) {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "a GitHub package import cannot leave the locked package",
            ));
        }
        let classified =
            crate::github_pkg_loader::classify_import(name, base, self.npm.manifest_root())
                .map_err(|reason| {
                    Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        reason,
                    )
                })?;
        match classified {
            vaeljs_npm::GithubPkgImport::Relative(raw) => Ok(raw),
            vaeljs_npm::GithubPkgImport::Node(node_spec) => {
                #[cfg(feature = "node-compat")]
                if self.node_compat
                    && let Some(canonical) = crate::node_compat::resolve_specifier(&node_spec)
                {
                    self.check_blocked_builtin(base, name, canonical)?;
                    return Ok(canonical.to_owned());
                }
                Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(&node_spec),
                    node_unsupported_reason(self.node_compat),
                ))
            }
            vaeljs_npm::GithubPkgImport::Npm {
                package_key,
                subpath,
            } => {
                let Some(lock_dir) = self.npm.manifest_root() else {
                    return Err(Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        "a GitHub package import cannot leave the locked package",
                    ));
                };
                self.npm
                    .resolve_pinned_npm_key(&package_key, subpath.as_deref(), lock_dir)
                    .map(|url| url.to_string())
                    .map_err(|reason| {
                        Error::new_resolving_message(
                            display_referrer(base),
                            display_specifier(name),
                            reason,
                        )
                    })
            }
        }
    }

    #[cfg(feature = "remote")]
    fn resolve_from_remote(&self, base: &str, name: &str, base_url: &Url) -> Result<String> {
        if self.remote.is_none() {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "remote module loading is disabled; create the Runtime with Runtime::with_remote to enable it",
            ));
        }
        if is_remote_relative_path(name) {
            let joined = base_url.join(name).map_err(|error| {
                Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    error.to_string(),
                )
            })?;
            return self.resolve_https_url(base, name, &joined);
        }
        let Ok(url) = Url::parse(name) else {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                BARE_SPECIFIER_REASON,
            ));
        };
        match url.scheme() {
            "https" => self.resolve_https_url(base, name, &url),
            "http" => Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "remote module URLs must use https:, not http:",
            )),
            "file" => Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "a remote module cannot import a file: URL; remote code may not read local files",
            )),
            scheme => Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                unsupported_scheme_reason(scheme, &url, self.node_compat),
            )),
        }
    }
}

impl Resolver for FileResolver {
    // Without `node-compat`, `ctx` is only forwarded to the attribute re-entry.
    #[allow(clippy::only_used_in_recursion)]
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        attributes: Option<ImportAttributes<'js>>,
    ) -> Result<String> {
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if crate::node_vm::foreign_context(ctx)
            || base.starts_with(vaeljs_node_core::vm::ORIGIN_PREFIX)
            // `<input>` is QuickJS's name for every eval/Function-created
            // script (direct, indirect, or via any *Function
            // constructor, deferred in a microtask/timer, or returned
            // closure). It carries no trustworthy referrer identity, so
            // it is always denied. Legitimate host-evaluated code must
            // carry a real filename instead: entrypoints are modules,
            // VM scripts use `vael-vm:` origins (denied above), and CJS
            // wrappers are evaluated via evalFunctionWithFilename under their
            // module filename. A CJS module tracked by the npm CJS
            // policy (any extension: `.js`, `.cjs`, `.CJS`, or none)
            // whose runtime has an active require(esm) confinement
            // scope is denied by policy-set membership, never by
            // filename extension.
            || base == "<input>"
            // The internal CJS runtime specifier is exempt from the
            // loaded-CJS clause only for the loader's own untyped
            // import from a minted facade referrer: the loader itself
            // imports it with the facade as referrer (facade_allowed
            // implies an `npm://` runtime referrer), and the dedicated
            // runtime-referrer check below still applies. A typed
            // (`with { type: ... }`) runtime import, or one from a
            // confined package file rather than a minted facade, is
            // not exempt and is denied here before any resolution can
            // probe the host filesystem. Every other clause above
            // (foreign context, vm origin, `<input>`) still denies it.
            || ctx.userdata::<crate::npm_cjs::NpmCjsRuntime>().is_some_and(|state| {
                state.policy.require_esm.confines_loaded_cjs(base)
                    && state.policy.require_esm.has_confined()
                    && !(name.eq_ignore_ascii_case(crate::npm_cjs::RUNTIME_SPECIFIER)
                        && attributes.is_none()
                        && state.policy.facade_allowed(base))
            })
        {
            return Err(crate::node_vm::import_denied(ctx));
        }
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if let Some(state) = ctx.userdata::<crate::npm_cjs::NpmCjsRuntime>() {
            let scope = &state.policy.require_esm;
            // Only the root `Module::import` of the URL prepare armed. A child
            // `import "npm://other-instance/..."` or `import(root, { with: ... })`
            // must not skip the referrer check or attribute validation.
            if matches!(base, "eval_script" | "")
                && attributes.is_none()
                && scope.take_import_root(name)
            {
                return Ok(name.to_owned());
            }
            let confined_eval = base == "<vaeljs:npm-cjs>"
                || (scope.has_confined() && is_untrusted_eval_referrer(base));
            if confined_eval && !self.is_allowed_node_builtin_specifier(name) {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    format!("require(esm) cannot load `{}`", display_specifier(name)),
                ));
            }
            if scope.confines(base) && is_refused_require_esm_specifier(name) {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    format!("require(esm) cannot load `{}`", display_specifier(name)),
                ));
            }
        }

        vaeljs_module_policy::import_attr::reject_forged_typed_name(name)
            .map_err(|error| attribute_resolve_error(base, name, error.message))?;
        let kind = classify_import_attributes(base, name, attributes.as_ref())?;
        if let Some(kind) = kind {
            vaeljs_module_policy::import_attr::reject_builtin_attribute(name, kind)
                .map_err(|error| attribute_resolve_error(base, name, error.message))?;
            let resolved = self.resolve(ctx, base, name, None)?;
            vaeljs_module_policy::import_attr::reject_builtin_attribute(&resolved, kind)
                .map_err(|error| attribute_resolve_error(base, name, error.message))?;
            return Ok(vaeljs_module_policy::import_attr::typed_module_name(
                kind, &resolved,
            ));
        }

        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if name == crate::npm_cjs::RUNTIME_SPECIFIER
            || name.eq_ignore_ascii_case(crate::npm_cjs::RUNTIME_SPECIFIER)
        {
            if crate::npm_cjs::runtime_referrer_allowed(base) {
                *self.cjs_runtime_referrer.borrow_mut() = Some(base.to_owned());
                return Ok(crate::npm_cjs::RUNTIME_SPECIFIER.to_owned());
            }
            *self.cjs_runtime_referrer.borrow_mut() = None;
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                format!(
                    "access denied for `{}`: internal CommonJS runtime may only be imported from npm: packages",
                    display_specifier(name)
                ),
            ));
        }

        // 0a. Referrer-locked internal `vael-host-native:*` modules.
        if is_scheme_ci(name, "vael-host-native") {
            if name == NATIVE_HOST_OPS_SPECIFIER && self.host_modules.find_native(base).is_some() {
                return Ok(NATIVE_HOST_OPS_SPECIFIER.to_owned());
            }
            if let Some(entry) = self.host_modules.find_native(name)
                && base == entry.specifier
            {
                return Ok(entry.native_specifier.clone());
            }
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                format!(
                    "access denied for `{}`: internal host native module may only be imported by its owning host module wrapper",
                    display_specifier(name)
                ),
            ));
        }

        // 0b. Opt-in `HostModule` built-in overrides (checked before built-ins & virtual-fs).
        // No `npm:` referrer (ESM package file or loaded CJS file alike)
        // may reach a custom host override; only an allowed `node:*`
        // builtin specifier passes this gate.
        if let Some(entry) = self.host_modules.find_by_specifier(name, Some(true)) {
            #[cfg(all(feature = "node-compat", feature = "npm", not(target_arch = "wasm32")))]
            if (is_npm_referrer(base)
                || ctx
                    .userdata::<crate::npm_cjs::NpmCjsRuntime>()
                    .is_some_and(|state| state.policy.require_esm.confines(base)))
                && !self.is_allowed_node_builtin_specifier(name)
            {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    format!("require(esm) cannot load `{}`", display_specifier(name)),
                ));
            }
            return Ok(entry.specifier.clone());
        }

        // 1. Canonical `vael:*` (case-insensitive scheme) and `node:*` built-ins.
        #[cfg(feature = "virtual-fs")]
        if self.virtual_fs.is_some()
            && let Some((scheme, path)) = name.split_once(':')
            && scheme.eq_ignore_ascii_case("vael")
        {
            if path == "fs" {
                self.check_blocked_builtin(base, name, crate::virtual_fs::SPECIFIER)?;
                return Ok(crate::virtual_fs::SPECIFIER.to_owned());
            }
            if matches!(
                path,
                "archive"
                    | "darwin/keychain"
                    | "darwin/launchd"
                    | "db"
                    | "db/migrate"
                    | "exec"
                    | "fetch"
                    | "freebsd/jails"
                    | "freebsd/rc"
                    | "fs/acl"
                    | "linux/keyring"
                    | "linux/libsecret"
                    | "linux/mounts"
                    | "linux/systemd"
                    | "os/keyring"
                    | "os/proc"
                    | "os/release"
                    | "os/service"
                    | "os/signals"
                    | "os/sysinfo"
                    | "os/user"
                    | "otel"
                    | "s3"
                    | "ssh"
                    | "unix/rlimit"
                    | "unix/signals"
                    | "unix/user"
                    | "win32/accounts"
                    | "win32/cred"
                    | "win32/env"
                    | "win32/registry"
                    | "win32/scheduler"
                    | "win32/service"
                    | "win32/shortcut"
            ) || path == "exec"
                || path.starts_with("exec/")
            {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    format!(
                        "the requested `vael:{path}` module is not available in virtual-fs mode"
                    ),
                ));
            }
        }
        if let Some(canonical) = resolve_vael_builtin(name) {
            self.check_blocked_builtin(base, name, canonical)?;
            return Ok(canonical.to_owned());
        }
        if !self.host_modules.has_specifier(name) && is_scheme_ci(name, "vael") {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "the requested `vael:` built-in module is not implemented in vaeljs-lite",
            ));
        }
        #[cfg(feature = "node-compat")]
        if self.node_compat
            && let Some(canonical) = crate::node_compat::resolve_specifier(name)
        {
            self.check_blocked_builtin(base, name, canonical)?;
            return Ok(canonical.to_owned());
        }
        if is_scheme_ci(name, "node") {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                node_unsupported_reason(self.node_compat),
            ));
        }

        // Non-override embedder `HostModule`s (checked before virtual-fs, npm,
        // `vael.jsonc`, and `package.json` so manifests cannot shadow host modules).
        // `npm://` referrers are handled separately so their CAS graph stays isolated.
        let is_npm_ref = {
            #[cfg(feature = "npm")]
            {
                is_npm_referrer(base)
            }
            #[cfg(not(feature = "npm"))]
            {
                false
            }
        };
        if !is_npm_ref && let Some(entry) = self.host_modules.find_by_specifier(name, Some(false)) {
            return Ok(entry.specifier.clone());
        }

        // 1b. Bounded in-memory virtual filesystem (never touches host `std::fs`).
        #[cfg(feature = "virtual-fs")]
        if let Some(vfs) = &self.virtual_fs {
            if is_windows_drive_path(name) {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    "Windows drive paths are not supported inside virtual filesystem",
                ));
            }
            if is_scheme_ci(name, "https")
                || is_scheme_ci(name, "http")
                || is_scheme_ci(name, "jsr")
                || is_scheme_ci(name, "npm")
                || is_scheme_ci(name, "gh")
                || is_scheme_ci(name, "github")
            {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    "remote and `npm:` module imports are not supported with `virtual-fs`",
                ));
            }
            let target_path: String = if let Ok(url) = Url::parse(name) {
                if url.scheme() == "file" {
                    decode_virtual_file_url(&url).map_err(|reason| {
                        Error::new_resolving_message(
                            display_referrer(base),
                            display_specifier(name),
                            reason,
                        )
                    })?
                } else {
                    return Err(Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        unsupported_scheme_reason(url.scheme(), &url, self.node_compat),
                    ));
                }
            } else if !is_path_specifier(name) {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    BARE_SPECIFIER_REASON,
                ));
            } else {
                name.to_owned()
            };
            let resolved = crate::virtual_fs::VirtualFs::resolve_module_path(base, &target_path)
                .map_err(|reason| {
                    Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        reason,
                    )
                })?;
            if !vfs.borrow().exists_file(&resolved) {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    format!("cannot resolve `{resolved}`: not found in virtual filesystem"),
                ));
            }
            return Ok(resolved);
        }

        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if self.bare_node_specifiers
            && self.node_compat
            && is_local_referrer(base)
            && vaeljs_node_core::canonical::is_known_bare_node_module(name)
        {
            let node_spec = format!("node:{name}");
            if let Some(canonical) = crate::node_compat::resolve_specifier(&node_spec) {
                self.check_blocked_builtin(base, name, canonical)?;
                return Ok(canonical.to_owned());
            }
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                node_unsupported_reason(self.node_compat),
            ));
        }

        // 2. Virtual `npm://` referrers stay strictly inside their CAS graph.
        #[cfg(feature = "npm")]
        if is_npm_referrer(base) {
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            let confined = ctx
                .userdata::<crate::npm_cjs::NpmCjsRuntime>()
                .is_some_and(|state| state.policy.require_esm.confines(base));
            #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
            let confined = false;
            let resolved = self.resolve_from_npm_referrer(base, name, confined)?;
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            if let Some(state) = ctx.userdata::<crate::npm_cjs::NpmCjsRuntime>()
                && state.policy.require_esm.confines(base)
            {
                state.policy.require_esm.note(&resolved);
            }
            return Ok(resolved);
        }
        #[cfg(feature = "npm")]
        if is_github_pkg_referrer(base) {
            return self.resolve_from_github_pkg(base, name);
        }
        if is_user_github_pkg(name) {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                "github-pkg: URLs are internal and cannot be imported",
            ));
        }

        // 3. `jsr:` specifiers and verified JSR graph referrers.
        #[cfg(feature = "remote")]
        if is_scheme_ci(name, "jsr") {
            return self.resolve_jsr_target(base, name, name);
        }
        #[cfg(not(feature = "remote"))]
        if is_scheme_ci(name, "jsr") {
            return self.resolve_jsr_target(base, name, name);
        }

        #[cfg(feature = "remote")]
        let referrer_is_jsr = self
            .remote
            .as_ref()
            .is_some_and(|r| r.is_jsr_loaded_str(base));
        #[cfg(not(feature = "remote"))]
        let referrer_is_jsr = false;

        #[cfg(feature = "remote")]
        if referrer_is_jsr {
            let remote = self
                .remote
                .as_ref()
                .expect("JSR referrer implies remote state");
            if RemoteState::is_jsr_relative_reference(name) {
                return remote.resolve_jsr_relative(name, base).map_err(|reason| {
                    Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        reason,
                    )
                });
            }
            if let Some(reason) = vaeljs_remote::jsr::local_file_reason(name) {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    reason,
                ));
            }
            if let Some(result) = remote.resolve_jsr_registry_https(name) {
                return result.map_err(|reason| {
                    Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        reason,
                    )
                });
            }
        }

        // 4. Local-only resolution (`vael.jsonc`, explicit `npm:`, `package.json`).
        let local_referrer = !referrer_is_jsr && is_local_referrer(base);
        if local_referrer {
            #[cfg(feature = "manifest")]
            if let Some(resolved) = self.resolve_with_import_resolver(base, name)? {
                return Ok(resolved);
            }

            if is_scheme_ci(name, "npm") {
                return self.resolve_npm_target(base, name, name);
            }

            #[cfg(feature = "npm")]
            if self.npm.is_enabled() {
                match self.npm.resolve_project_specifier(name, base) {
                    Ok(Some(ProjectTarget::LocalFile(path))) => {
                        return canonicalize_module_path(base, name, &path);
                    }
                    Ok(Some(ProjectTarget::NpmModule(url))) => return Ok(url.to_string()),
                    Ok(None) => {}
                    Err(reason) => {
                        return Err(Error::new_resolving_message(
                            display_referrer(base),
                            display_specifier(name),
                            reason,
                        ));
                    }
                }
            }
        }

        #[cfg(all(feature = "npm", feature = "manifest"))]
        if vaeljs_manifest::GithubPackageSpecifier::is_package_form(name) {
            return match vaeljs_manifest::GithubPackageSpecifier::parse(name) {
                Ok(package) => self.resolve_github_package(base, &package, None),
                Err(error) => Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    error.to_string(),
                )),
            };
        }
        #[cfg(all(feature = "npm", feature = "manifest"))]
        if let Some(resolver) = &self.import_resolver
            && let Some((package, subpath)) = resolver.github_package_import(name)
        {
            return self.resolve_github_package(base, &package, subpath.as_deref());
        }

        // 5. `gh:` / `github:` (available from both local and remote/JSR referrers).
        #[cfg(feature = "remote")]
        if let Some(github) = github_url(name) {
            return match github {
                Ok(url) => self.resolve_https_url(base, name, &url),
                Err(reason) => Err(Error::new_resolving_message(
                    display_referrer(base),
                    "<invalid GitHub specifier>",
                    reason,
                )),
            };
        }
        #[cfg(not(feature = "remote"))]
        if is_scheme_ci(name, "gh") || is_scheme_ci(name, "github") {
            return Err(Error::new_resolving_message(
                display_referrer(base),
                "<GitHub specifier>",
                "remote module loading is not enabled in this build",
            ));
        }

        // 6. Remote `https:` / JSR referrers never consult local filesystem paths.
        #[cfg(all(feature = "npm", feature = "remote"))]
        if self.remote.is_none()
            && vaeljs_npm::is_jsr_module_url(base)
            && let Some(resolved) = self.try_locked_jsr_child(base, name)?
        {
            return Ok(resolved);
        }
        #[cfg(feature = "remote")]
        if let Ok(base_url) = Url::parse(base)
            && !is_windows_drive_path(base)
            && base_url.scheme() == "https"
        {
            #[cfg(feature = "npm")]
            if self.remote.is_none() && vaeljs_npm::is_jsr_module_url(base) {
                return Err(Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    "not in vael.lock; run vjs install or pass --allow-remote. jsr: modules require remote module loading",
                ));
            }
            return self.resolve_from_remote(base, name, &base_url);
        }

        // 7. Explicit `https:` / `http:` from local referrers.
        if !is_windows_drive_path(name)
            && let Ok(url) = Url::parse(name)
        {
            match url.scheme() {
                "https" => return self.resolve_https_target(base, name, name),
                "http" => {
                    return Err(Error::new_resolving_message(
                        display_referrer(base),
                        display_specifier(name),
                        "remote module URLs must use https:, not http:",
                    ));
                }
                _ => {}
            }
        }

        // 8. Local file / `file:` URL resolution.
        let path = candidate_path_with_compat(base, name, self.node_compat)?;
        canonicalize_module_path(base, name, &path)
    }
}

fn canonicalize_module_path(base: &str, name: &str, path: &Path) -> Result<String> {
    let canonical = std::fs::canonicalize(path).map_err(|error| {
        Error::new_resolving_message(
            display_referrer(base),
            display_specifier(name),
            format!("cannot resolve `{}`: {error}", path.display()),
        )
    })?;
    canonical.to_str().map(str::to_owned).ok_or_else(|| {
        Error::new_resolving_message(
            display_referrer(base),
            display_specifier(name),
            format!("resolved path `{}` is not valid UTF-8", canonical.display()),
        )
    })
}

fn node_unsupported_reason(node_compat: bool) -> &'static str {
    if !cfg!(feature = "node-compat") {
        "the `node:` scheme is not implemented in vaeljs-lite; use a relative path, an absolute path, or a file: URL"
    } else if !node_compat {
        "Node.js built-in modules are disabled (--no-node-compat)"
    } else {
        "the requested `node:` module is not implemented in vaeljs-lite"
    }
}

fn unsupported_scheme_reason(scheme: &str, url: &Url, node_compat: bool) -> String {
    if !url.username().is_empty() || url.password().is_some() {
        return "cannot resolve a URL with a username or password; credentials are not supported"
            .to_string();
    }
    match scheme {
        "node" => node_unsupported_reason(node_compat).to_string(),
        "npm" => {
            if cfg!(feature = "npm") {
                "npm: modules are only allowed from local modules when npm resolution is enabled"
                    .to_string()
            } else {
                "npm: modules are not implemented".to_string()
            }
        }
        "jsr" => "jsr: modules require remote module loading; create the Runtime with Runtime::with_remote (vjs-lite --allow-remote) to enable them".to_string(),
        "http" => "remote module URLs must use https:, not http:".to_string(),
        "https" => "remote module loading is disabled; create the Runtime with Runtime::with_remote to enable it".to_string(),
        _ => format!(
            "the `{scheme}:` scheme is not implemented in vaeljs-lite; use a relative path, an absolute path, or a file: URL"
        ),
    }
}

#[cfg(test)]
fn candidate_path(base: &str, name: &str) -> Result<PathBuf> {
    candidate_path_with_compat(base, name, true)
}

fn candidate_path_with_compat(base: &str, name: &str, node_compat: bool) -> Result<PathBuf> {
    if is_windows_drive_path(name) {
        return Ok(PathBuf::from(name));
    }

    if let Ok(url) = Url::parse(name) {
        return match url.scheme() {
            "file" => file_url_to_path(&url).map_err(|()| {
                Error::new_resolving_message(
                    display_referrer(base),
                    display_specifier(name),
                    "file: URL does not name a local filesystem path",
                )
            }),
            "node" => Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                node_unsupported_reason(node_compat),
            )),
            scheme => Err(Error::new_resolving_message(
                display_referrer(base),
                display_specifier(name),
                unsupported_scheme_reason(scheme, &url, node_compat),
            )),
        };
    }

    if !is_path_specifier(name) {
        return Err(Error::new_resolving_message(
            display_referrer(base),
            display_specifier(name),
            BARE_SPECIFIER_REASON,
        ));
    }

    let path = Path::new(name);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let directory = Path::new(base).parent().unwrap_or_else(|| Path::new("."));
    Ok(directory.join(path))
}

/// Returns whether a specifier is a Windows drive path such as `C:\main.js`.
pub(crate) fn is_windows_drive_path(specifier: &str) -> bool {
    let bytes = specifier.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// Returns whether `specifier` is a Windows verbatim path (`\\?\C:\...`).
///
/// Checked before [`Url::parse`], which rejects `\\?\`.
pub(crate) fn is_windows_verbatim_path(specifier: &str) -> bool {
    specifier.starts_with(r"\\?\")
}

/// Returns whether `referrer` is a local filesystem path or a `file:` URL.
///
/// QuickJS names local modules with raw OS paths (`/app/direct.js`,
/// `C:\app\direct.js`, `\\?\C:\app\direct.js`), not `file:///` URLs. Non-file
/// schemes (`https:`, `http:`, `npm:`, `github-pkg:`, `jsr:`, `vael:`, `node:`)
/// are not local. An empty referrer is not local.
pub(crate) fn is_local_referrer(referrer: &str) -> bool {
    if referrer.is_empty() {
        return false;
    }
    if is_windows_drive_path(referrer) || is_windows_verbatim_path(referrer) {
        return true;
    }
    match Url::parse(referrer) {
        Ok(url) => url.scheme() == "file",
        Err(_) => true,
    }
}

fn is_scheme_ci(specifier: &str, target: &str) -> bool {
    specifier
        .split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(target))
}

#[cfg(feature = "remote")]
fn is_remote_relative_path(specifier: &str) -> bool {
    specifier.starts_with('/') || specifier.starts_with("./") || specifier.starts_with("../")
}

#[cfg(all(feature = "npm", feature = "node-compat"))]
fn is_bare_node_candidate(specifier: &str) -> bool {
    !specifier.is_empty()
        && !specifier.starts_with('.')
        && !specifier.starts_with('/')
        && !specifier.starts_with('#')
        && !specifier.contains(':')
        && !specifier.contains('\\')
        && !is_windows_drive_path(specifier)
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
fn is_untrusted_eval_referrer(referrer: &str) -> bool {
    matches!(referrer, "" | "<input>" | "eval_script") || referrer.starts_with("<vaeljs:")
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
fn is_refused_require_esm_specifier(specifier: &str) -> bool {
    let scheme = specifier.split_once(':').map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| {
        scheme.eq_ignore_ascii_case("vael")
            || scheme.eq_ignore_ascii_case("file")
            || scheme.eq_ignore_ascii_case("https")
            || scheme.eq_ignore_ascii_case("http")
    })
}

#[cfg(feature = "npm")]
fn is_npm_referrer(referrer: &str) -> bool {
    !is_windows_drive_path(referrer) && Url::parse(referrer).is_ok_and(|url| url.scheme() == "npm")
}

#[cfg(feature = "npm")]
fn is_github_pkg_referrer(referrer: &str) -> bool {
    !is_windows_drive_path(referrer)
        && Url::parse(referrer).is_ok_and(|url| url.scheme() == "github-pkg")
}

fn is_user_github_pkg(specifier: &str) -> bool {
    specifier
        .get(..11)
        .is_some_and(|head| head.eq_ignore_ascii_case("github-pkg:"))
}

/// Formats a specifier for an error without credentials, query, or fragment.
pub(crate) fn display_specifier(specifier: &str) -> String {
    if is_windows_drive_path(specifier) {
        return specifier.to_owned();
    }
    match Url::parse(specifier) {
        Ok(url)
            if matches!(url.scheme(), "https" | "http")
                || !url.username().is_empty()
                || url.password().is_some() =>
        {
            redact_parsed_url(&url)
        }
        Ok(_) | Err(_) => specifier
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

fn display_referrer(referrer: &str) -> String {
    if is_windows_drive_path(referrer) {
        return referrer.to_owned();
    }
    match Url::parse(referrer) {
        Ok(url)
            if matches!(url.scheme(), "https" | "http")
                || !url.username().is_empty()
                || url.password().is_some() =>
        {
            redact_parsed_url(&url)
        }
        _ => referrer.to_owned(),
    }
}

fn redact_parsed_url(url: &Url) -> String {
    #[cfg(feature = "remote")]
    if matches!(url.scheme(), "https" | "http") {
        return display_url(url);
    }
    let mut sanitized = url.clone();
    let _ = sanitized.set_username("");
    let _ = sanitized.set_password(None);
    sanitized.set_query(None);
    sanitized.set_fragment(None);
    sanitized.to_string()
}

/// Host payload for one typed JSON or bytes module.
///
/// The value is built in [`AttributeModule::evaluate`] with QuickJS's native
/// JSON parser or `Uint8Array` constructor. It is never emitted as source that
/// looks up `JSON.parse`, `Uint8Array`, or `String.prototype.charCodeAt`.
enum AttributePayload {
    Json(String),
    Bytes(Vec<u8>),
}

/// Payloads waiting for native module evaluation, keyed by the typed module name.
struct AttributePayloads {
    map: RefCell<HashMap<String, AttributePayload>>,
}

// Safety: the payload map holds owned Rust bytes, not a JavaScript value, so
// its layout does not depend on the context lifetime.
unsafe impl<'js> JsLifetime<'js> for AttributePayloads {
    type Changed<'to> = AttributePayloads;
}

/// Native module whose default export is a host-built JSON value or `Uint8Array`.
struct AttributeModule;

impl ModuleDef for AttributeModule {
    fn declare(declarations: &Declarations<'_>) -> Result<()> {
        declarations.declare("default")?;
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        let name: String = exports.module().name()?;
        let payload = {
            let store = ctx.userdata::<AttributePayloads>().ok_or(Error::Unknown)?;
            store.map.borrow_mut().remove(&name).ok_or(Error::Unknown)?
        };
        let value = match payload {
            AttributePayload::Json(text) => ctx.json_parse(text)?,
            AttributePayload::Bytes(bytes) => {
                TypedArray::<u8>::new(ctx.clone(), bytes)?.into_value()
            }
        };
        exports.export("default", value)?;
        Ok(())
    }
}

fn store_attribute_payload(ctx: &Ctx<'_>, name: &str, payload: AttributePayload) -> Result<()> {
    if let Some(store) = ctx.userdata::<AttributePayloads>() {
        store.map.borrow_mut().insert(name.to_owned(), payload);
        return Ok(());
    }
    let mut map = HashMap::new();
    map.insert(name.to_owned(), payload);
    ctx.store_userdata(AttributePayloads {
        map: RefCell::new(map),
    })
    .map_err(|_| Error::Unknown)?;
    Ok(())
}

fn prepare_json_text(
    bytes: &[u8],
    content_type: Option<&str>,
    policy_path: &str,
) -> std::result::Result<String, String> {
    use vaeljs_module_policy::import_attr::{
        allow_json_body, enforce_size, require_utf8, strip_utf8_bom, validate_json,
    };
    enforce_size(bytes.len()).map_err(|error| error.message)?;
    allow_json_body(policy_path, content_type).map_err(|error| error.message)?;
    let text = require_utf8(bytes).map_err(|error| error.message)?;
    let text = strip_utf8_bom(text);
    validate_json(text).map_err(|error| error.message)?;
    Ok(text.to_owned())
}

fn synthesize_text_module(bytes: &[u8]) -> std::result::Result<String, String> {
    use vaeljs_module_policy::import_attr::{require_utf8, synthetic_text_module};
    let text = require_utf8(bytes).map_err(|error| error.message)?;
    Ok(synthetic_text_module(text))
}

/// Reads at most [`MAX_ATTRIBUTE_MODULE_BYTES`](vaeljs_module_policy::import_attr::MAX_ATTRIBUTE_MODULE_BYTES)
/// plus one byte. The extra byte lets [`enforce_size`](vaeljs_module_policy::import_attr::enforce_size)
/// reject an oversize file without allocating the rest of it.
fn read_capped_attribute_file(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let limit = vaeljs_module_policy::import_attr::MAX_ATTRIBUTE_MODULE_BYTES as u64 + 1;
    let mut bytes = Vec::new();
    file.by_ref().take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(all(feature = "npm", feature = "remote"))]
fn load_locked_jsr_raw(npm: &NpmLoader, name: &str) -> Result<Vec<u8>> {
    let lockfile = npm
        .lockfile_for_jsr(name)
        .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?
        .ok_or_else(|| {
            Error::new_loading_message(display_specifier(name), "the JSR module is not pinned")
        })?;
    let cas = npm
        .cas_for_jsr()
        .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?;
    vaeljs_npm::load_locked_url(&lockfile, &cas, name)
        .map_err(|error| Error::new_loading_message(display_specifier(name), error.to_string()))
}

#[cfg(feature = "npm")]
fn load_locked_jsr_bytes(npm: &NpmLoader, name: &str) -> Result<Option<Vec<u8>>> {
    let Some(lockfile) = npm
        .lockfile_for_jsr(name)
        .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?
    else {
        return Ok(None);
    };
    let cas = npm
        .cas_for_jsr()
        .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?;
    let bytes = vaeljs_npm::load_locked_url(&lockfile, &cas, name)
        .map_err(|error| Error::new_loading_message(display_specifier(name), error.to_string()))?;
    let path = Url::parse(name)
        .ok()
        .map(|url| url.path().to_owned())
        .unwrap_or_else(|| name.to_owned());
    let format = module_format(Path::new(&path))
        .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?;
    let source = match format {
        ModuleFormat::JavaScript => bytes,
        ModuleFormat::TypeScript => {
            #[cfg(not(feature = "typescript"))]
            {
                let _ = bytes;
                return Err(Error::new_loading_message(
                    display_specifier(name),
                    "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file",
                ));
            }
            #[cfg(feature = "typescript")]
            {
                let code = String::from_utf8(bytes).map_err(|_| {
                    Error::new_loading_message(
                        display_specifier(name),
                        "the TypeScript file is not valid UTF-8",
                    )
                })?;
                let url = Url::parse(name).map_err(|error| {
                    Error::new_loading_message(display_specifier(name), error.to_string())
                })?;
                vaeljs_module_policy::typescript::strip(&url, code)
                    .map(|stripped| stripped.into_bytes())
                    .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?
            }
        }
    };
    Ok(Some(source))
}

/// Reads and declares an ECMAScript or erasable TypeScript module for QuickJS.
pub(super) struct FileLoader {
    #[cfg(feature = "remote")]
    remote: Option<Rc<RemoteState>>,
    #[cfg(feature = "npm")]
    npm: Rc<NpmLoader>,
    #[cfg(feature = "virtual-fs")]
    virtual_fs: Option<Rc<RefCell<crate::virtual_fs::VirtualFs>>>,
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(super) node_compat: bool,
    blocked_builtins: HashSet<String>,
    #[cfg_attr(not(feature = "typescript"), allow(dead_code))]
    max_ts_file_bytes: Option<usize>,
    host_modules: HostModuleTable,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    cjs_runtime_referrer: Rc<RefCell<Option<String>>>,
}

impl FileLoader {
    pub(super) fn new(
        #[cfg(feature = "remote")] remote: Option<Rc<RemoteState>>,
        #[cfg(feature = "npm")] npm: Rc<NpmLoader>,
        #[cfg(feature = "virtual-fs")] virtual_fs: Option<
            Rc<RefCell<crate::virtual_fs::VirtualFs>>,
        >,
        node_compat: bool,
        max_ts_file_bytes: Option<usize>,
        host_modules: HostModuleTable,
    ) -> Self {
        Self {
            #[cfg(feature = "remote")]
            remote,
            #[cfg(feature = "npm")]
            npm,
            #[cfg(feature = "virtual-fs")]
            virtual_fs,
            node_compat,
            blocked_builtins: HashSet::new(),
            max_ts_file_bytes,
            host_modules,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            cjs_runtime_referrer: Rc::new(RefCell::new(None)),
        }
    }

    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    pub(super) fn with_blocked_builtins(mut self, blocked: Vec<String>) -> Self {
        self.blocked_builtins = blocked.into_iter().collect();
        self
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(super) fn set_cjs_runtime_referrer(&mut self, referrer: Rc<RefCell<Option<String>>>) {
        self.cjs_runtime_referrer = referrer;
    }

    #[cfg(all(feature = "npm", feature = "node-compat", not(target_arch = "wasm32")))]
    fn load_npm_cjs<'js>(
        &self,
        ctx: &Ctx<'js>,
        name: &str,
        url: &Url,
    ) -> Result<Module<'js, Declared>> {
        if url.query() == Some(vaeljs_npm::resolver::JSON_ROOT_FACADE_QUERY) {
            let mut file_url = url.clone();
            file_url.set_query(None);
            if let Some(state) = ctx.userdata::<crate::npm_cjs::NpmCjsRuntime>() {
                state.policy.mint_facade(name);
                state.policy.mint_facade(file_url.as_str());
            }
            let source = vaeljs_module_policy::render_cjs_facade(file_url.as_str(), &[]);
            return Module::declare(ctx.clone(), name, source);
        }
        let (file, bytes) = self
            .npm
            .load_classified(url)
            .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?;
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
        let prepared = crate::npm_cjs::source_for_kind(name, bytes, &file, follow)
            .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?;
        let source = match prepared {
            crate::npm_cjs::NpmBytes::JavaScript(bytes) => bytes,
            crate::npm_cjs::NpmBytes::Facade(code) => {
                if let Some(state) = ctx.userdata::<crate::npm_cjs::NpmCjsRuntime>() {
                    state.policy.mint_facade(name);
                }
                code.into_bytes()
            }
            crate::npm_cjs::NpmBytes::TypeScript(bytes) => {
                #[cfg(not(feature = "typescript"))]
                {
                    let _ = bytes;
                    return Err(Error::new_loading_message(
                        display_specifier(name),
                        "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file",
                    ));
                }
                #[cfg(feature = "typescript")]
                {
                    check_ts_file_size(name, &bytes, self.max_ts_file_bytes)?;
                    let code = String::from_utf8(bytes).map_err(|_| {
                        Error::new_loading_message(
                            display_specifier(name),
                            "the TypeScript file is not valid UTF-8",
                        )
                    })?;
                    vaeljs_module_policy::typescript::strip(url, code)
                        .map_err(|reason| {
                            Error::new_loading_message(display_specifier(name), reason)
                        })?
                        .into_bytes()
                }
            }
        };
        let module = Module::declare(ctx.clone(), name, source)?;
        set_import_meta_url(&module, name)?;
        Ok(module)
    }
}

#[cfg(feature = "typescript")]
fn check_ts_file_size(name: &str, bytes: &[u8], limit: Option<usize>) -> Result<()> {
    if let Some(max_bytes) = limit
        && bytes.len() > max_bytes
    {
        return Err(Error::new_loading_message(
            display_specifier(name),
            format!(
                "TypeScript file exceeds maximum size of {max_bytes} bytes ({} bytes)",
                bytes.len()
            ),
        ));
    }
    Ok(())
}

impl FileLoader {
    #[cfg(feature = "npm")]
    fn load_github_pkg<'js>(&self, ctx: &Ctx<'js>, name: &str) -> Result<Module<'js, Declared>> {
        let url = Url::parse(name).map_err(|error| {
            Error::new_loading_message(display_specifier(name), error.to_string())
        })?;
        let Some(cache_root) = self.npm.cache_root() else {
            return Err(Error::new_loading_message(
                display_specifier(name),
                "no CAS cache directory is configured",
            ));
        };
        let (bytes, format) =
            crate::github_pkg_loader::load_verified(&url, cache_root, self.npm.manifest_root())
                .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?;
        let source = match format {
            ModuleFormat::JavaScript => bytes,
            ModuleFormat::TypeScript => {
                #[cfg(not(feature = "typescript"))]
                {
                    return Err(Error::new_loading_message(
                        display_specifier(name),
                        "TypeScript is not enabled in this build",
                    ));
                }
                #[cfg(feature = "typescript")]
                {
                    let code = String::from_utf8(bytes).map_err(|_| {
                        Error::new_loading_message(
                            display_specifier(name),
                            "the TypeScript file is not valid UTF-8",
                        )
                    })?;
                    vaeljs_module_policy::typescript::strip(&url, code)
                        .map_err(|reason| {
                            Error::new_loading_message(display_specifier(name), reason)
                        })?
                        .into_bytes()
                }
            }
        };
        let module = Module::declare(ctx.clone(), name, source)?;
        set_import_meta_url(&module, name)?;
        Ok(module)
    }

    fn load_typed_attribute<'js>(
        &self,
        ctx: &Ctx<'js>,
        module_name: &str,
        canonical: &str,
        kind: vaeljs_module_policy::import_attr::ImportAttrKind,
    ) -> Result<Module<'js, Declared>> {
        let (bytes, content_type, policy_path) = self.read_attribute_bytes(canonical)?;
        let module = match kind {
            vaeljs_module_policy::import_attr::ImportAttrKind::Text => {
                let source = synthesize_text_module(&bytes).map_err(|error| {
                    Error::new_loading_message(display_specifier(canonical), error)
                })?;
                Module::declare(ctx.clone(), module_name, source.as_str())?
            }
            vaeljs_module_policy::import_attr::ImportAttrKind::Json => {
                let text = prepare_json_text(&bytes, content_type.as_deref(), &policy_path)
                    .map_err(|error| {
                        Error::new_loading_message(display_specifier(canonical), error)
                    })?;
                store_attribute_payload(ctx, module_name, AttributePayload::Json(text))?;
                Module::declare_def::<AttributeModule, _>(ctx.clone(), module_name)?
            }
            vaeljs_module_policy::import_attr::ImportAttrKind::Bytes => {
                vaeljs_module_policy::import_attr::enforce_size(bytes.len()).map_err(|error| {
                    Error::new_loading_message(display_specifier(canonical), error.message)
                })?;
                store_attribute_payload(ctx, module_name, AttributePayload::Bytes(bytes))?;
                Module::declare_def::<AttributeModule, _>(ctx.clone(), module_name)?
            }
        };
        let meta = if canonical.starts_with("https:") || canonical.starts_with("npm:") {
            canonical.to_owned()
        } else {
            local_meta_url(canonical)
        };
        set_import_meta_url(&module, &meta)?;
        Ok(module)
    }

    fn read_attribute_bytes(&self, canonical: &str) -> Result<(Vec<u8>, Option<String>, String)> {
        #[cfg(feature = "npm")]
        if canonical.starts_with("npm://") {
            let mut url = Url::parse(canonical).map_err(|error| {
                Error::new_loading_message(display_specifier(canonical), error.to_string())
            })?;
            if url.query() == Some(vaeljs_npm::resolver::JSON_ROOT_FACADE_QUERY) {
                url.set_query(None);
            }
            let bytes = self.npm.read_pinned_bytes(&url).map_err(|reason| {
                Error::new_loading_message(display_specifier(canonical), reason)
            })?;
            return Ok((bytes, None, url.path().to_owned()));
        }
        #[cfg(feature = "npm")]
        if canonical.starts_with("github-pkg:") {
            let url = Url::parse(canonical).map_err(|error| {
                Error::new_loading_message(display_specifier(canonical), error.to_string())
            })?;
            let Some(cache_root) = self.npm.cache_root() else {
                return Err(Error::new_loading_message(
                    display_specifier(canonical),
                    "no CAS cache directory is configured",
                ));
            };
            let bytes = crate::github_pkg_loader::read_verified_bytes(
                &url,
                cache_root,
                self.npm.manifest_root(),
            )
            .map_err(|reason| Error::new_loading_message(display_specifier(canonical), reason))?;
            let path = vaeljs_npm::parse_github_pkg_url(canonical)
                .map(|parsed| parsed.path)
                .unwrap_or_else(|_| url.path().to_owned());
            return Ok((bytes, None, path));
        }
        #[cfg(all(feature = "npm", feature = "remote"))]
        if self.npm.is_locked_jsr_url(canonical) {
            let bytes = load_locked_jsr_raw(&self.npm, canonical)?;
            let path = Url::parse(canonical)
                .ok()
                .map(|url| url.path().to_owned())
                .unwrap_or_else(|| canonical.to_owned());
            return Ok((bytes, None, path));
        }
        #[cfg(feature = "remote")]
        if !is_windows_drive_path(canonical)
            && let Ok(url) = Url::parse(canonical)
            && url.scheme() == "https"
        {
            let Some(remote) = &self.remote else {
                return Err(Error::new_loading_message(
                    display_specifier(canonical),
                    "remote module loading is disabled",
                ));
            };
            vaeljs_remote::validate_url(&url).map_err(|error| {
                Error::new_loading_message(display_specifier(canonical), error.to_string())
            })?;
            let fetched = remote.client().fetch(&url).map_err(|error| {
                Error::new_loading_message(display_specifier(canonical), error.to_string())
            })?;
            let path = fetched.final_url.path().to_owned();
            return Ok((fetched.body, fetched.content_type, path));
        }
        #[cfg(feature = "virtual-fs")]
        if let Some(vfs) = &self.virtual_fs {
            let bytes = vfs.borrow().read_file(canonical, None).map_err(|error| {
                Error::new_loading_message(display_specifier(canonical), error.to_string())
            })?;
            return Ok((bytes, None, canonical.to_owned()));
        }
        let bytes = read_capped_attribute_file(Path::new(canonical)).map_err(|error| {
            Error::new_loading_message(
                display_specifier(canonical),
                format!("cannot read file: {error}"),
            )
        })?;
        Ok((bytes, None, canonical.to_owned()))
    }
}

impl Loader for FileLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Result<Module<'js, Declared>> {
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if crate::node_vm::foreign_context(ctx)
            || name.starts_with(vaeljs_node_core::vm::ORIGIN_PREFIX)
        {
            return Err(crate::node_vm::import_denied(ctx));
        }
        if let Some((kind, canonical)) =
            vaeljs_module_policy::import_attr::split_typed_module_name(name)
        {
            return self.load_typed_attribute(ctx, name, canonical, kind);
        }
        if name == NATIVE_HOST_OPS_SPECIFIER {
            return Module::declare_def::<crate::host_bridge::HostOpsModule, _>(ctx.clone(), name);
        }
        if let Some(entry) = self.host_modules.find_native(name) {
            return Module::declare(ctx.clone(), name, entry.native_source.as_str());
        }
        if let Some(entry) = self.host_modules.find_by_specifier(name, Some(true)) {
            return Module::declare(ctx.clone(), name, entry.wrapper_source.as_str());
        }
        #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
        if name == vaeljs_builtins::stdio::SPECIFIER {
            return Module::declare_def::<crate::stdio::StdioModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "node-compat")]
        if self.node_compat
            && let Some(canonical) = crate::node_compat::resolve_specifier(name)
        {
            // Defense in depth (Audit L-4): re-check the embedder block
            // list at load time, matching the V8 loader, in case a
            // specifier reached `load()` without going through resolve.
            if vaeljs_module_policy::is_builtin_blocked(
                canonical,
                self.blocked_builtins.iter().map(String::as_str),
            ) {
                return Err(Error::new_loading_message(
                    display_specifier(name),
                    "built-in module is disabled",
                ));
            }
            return crate::node_compat::declare_module(ctx, canonical);
        }
        #[cfg(feature = "virtual-fs")]
        if self.virtual_fs.is_some()
            && let Some((scheme, path)) = name.split_once(':')
            && scheme.eq_ignore_ascii_case("vael")
            && (matches!(
                path,
                "archive"
                    | "darwin/keychain"
                    | "darwin/launchd"
                    | "db"
                    | "db/migrate"
                    | "exec"
                    | "fetch"
                    | "freebsd/jails"
                    | "freebsd/rc"
                    | "fs/acl"
                    | "linux/keyring"
                    | "linux/libsecret"
                    | "linux/mounts"
                    | "linux/systemd"
                    | "os/keyring"
                    | "os/proc"
                    | "os/release"
                    | "os/service"
                    | "os/signals"
                    | "os/sysinfo"
                    | "os/user"
                    | "otel"
                    | "s3"
                    | "ssh"
                    | "unix/rlimit"
                    | "unix/signals"
                    | "unix/user"
                    | "win32/accounts"
                    | "win32/cred"
                    | "win32/env"
                    | "win32/registry"
                    | "win32/scheduler"
                    | "win32/service"
                    | "win32/shortcut"
            ) || path == "exec"
                || path.starts_with("exec/"))
        {
            return Err(Error::new_loading_message(
                display_specifier(name),
                format!("the requested `vael:{path}` module is not available in virtual-fs mode"),
            ));
        }
        #[cfg(feature = "vael-archive")]
        if name == crate::archive::SPECIFIER {
            return Module::declare_def::<crate::archive::ArchiveModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
        if name == crate::s3::SPECIFIER {
            return Module::declare_def::<crate::s3::S3Module, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
        if name == crate::keepass::SPECIFIER {
            return Module::declare_def::<crate::keepass::KeepassModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-crypto")]
        if name == crate::crypto::SPECIFIER {
            return Module::declare_def::<crate::crypto::CryptoModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
        if name == vaeljs_builtins::db::SPECIFIER {
            return Module::declare(ctx.clone(), name, vaeljs_builtins::db::ESM_SOURCE);
        }
        #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
        if name == vaeljs_builtins::db::MIGRATE_SPECIFIER {
            return Module::declare(ctx.clone(), name, vaeljs_builtins::db::MIGRATE_ESM_SOURCE);
        }
        #[cfg(feature = "vael-config")]
        if name == crate::config::SPECIFIER {
            return Module::declare_def::<crate::config::ConfigModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-config")]
        if name == crate::config::DOTENV_SPECIFIER {
            return Module::declare_def::<crate::config::ConfigDotenvModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-config")]
        if name == crate::config::ENV_SPECIFIER {
            return Module::declare_def::<crate::config::ConfigEnvModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-config")]
        if name == crate::config::JSON_SPECIFIER {
            return Module::declare_def::<crate::config::ConfigJsonModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-config")]
        if name == crate::config::JSONC_SPECIFIER {
            return Module::declare_def::<crate::config::ConfigJsoncModule, _>(ctx.clone(), name);
        }
        #[cfg(all(
            feature = "vael-config",
            feature = "config-keepass",
            not(target_arch = "wasm32")
        ))]
        if name == crate::config::KEEPASS_SPECIFIER {
            return Module::declare_def::<crate::config::ConfigKeepassModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-config")]
        if name == crate::config::MAP_SPECIFIER {
            return Module::declare_def::<crate::config::ConfigMapModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-config")]
        if name == crate::config::TOML_SPECIFIER {
            return Module::declare_def::<crate::config::ConfigTomlModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-config")]
        if name == crate::config::YAML_SPECIFIER {
            return Module::declare_def::<crate::config::ConfigYamlModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-dotenv")]
        if name == crate::dotenv::SPECIFIER {
            return Module::declare_def::<crate::dotenv::DotenvModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-env")]
        if name == crate::env::SPECIFIER {
            return Module::declare_def::<crate::env::EnvModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-exec")]
        if name == crate::exec::SPECIFIER {
            return Module::declare_def::<crate::exec::ExecModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == crate::exec::SCRIPT_SPECIFIER {
            return Module::declare_def::<crate::exec::ExecScriptModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/sh" {
            return Module::declare_def::<crate::exec::ExecShModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/bash" {
            return Module::declare_def::<crate::exec::ExecBashModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/pwsh" {
            return Module::declare_def::<crate::exec::ExecPwshModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/powershell" {
            return Module::declare_def::<crate::exec::ExecPowershellModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/cmd" {
            return Module::declare_def::<crate::exec::ExecCmdModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/python" {
            return Module::declare_def::<crate::exec::ExecPythonModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/uv" {
            return Module::declare_def::<crate::exec::ExecUvModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/node" {
            return Module::declare_def::<crate::exec::ExecNodeModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/deno" {
            return Module::declare_def::<crate::exec::ExecDenoModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/bun" {
            return Module::declare_def::<crate::exec::ExecBunModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/go" {
            return Module::declare_def::<crate::exec::ExecGoModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/dotnet" {
            return Module::declare_def::<crate::exec::ExecDotnetModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        if name == "vael:exec/ruby" {
            return Module::declare_def::<crate::exec::ExecRubyModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-fetch")]
        if name == crate::fetch::SPECIFIER {
            return Module::declare_def::<crate::fetch::FetchModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "virtual-fs")]
        if self.virtual_fs.is_some() && name == crate::virtual_fs::SPECIFIER {
            return Module::declare(ctx.clone(), name, vaeljs_builtins::fs::ESM_JS);
        }
        #[cfg(feature = "vael-fs")]
        if name == vaeljs_std::fs::SPECIFIER {
            return Module::declare(ctx.clone(), name, vaeljs_builtins::fs::ESM_JS);
        }
        #[cfg(feature = "vael-fs")]
        if name == crate::fs_acl::SPECIFIER {
            #[cfg(feature = "virtual-fs")]
            if self.virtual_fs.is_some() {
                return Err(Error::new_loading_message(
                    display_specifier(name),
                    "the requested `vael:fs/acl` module is not available in virtual-fs mode",
                ));
            }
            return Module::declare_def::<crate::fs_acl::FsAclModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-html")]
        if name == crate::html::SPECIFIER {
            return Module::declare_def::<crate::html::HtmlModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-os")]
        if name == crate::os::SPECIFIER {
            return Module::declare_def::<crate::os::OsModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-os")]
        if name == crate::os::DIRS_SPECIFIER {
            return Module::declare_def::<crate::os::OsDirsModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        if name == crate::os::RELEASE_SPECIFIER {
            return Module::declare_def::<crate::os::OsReleaseModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        if name == crate::os::USER_SPECIFIER {
            return Module::declare_def::<crate::os::OsUserModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        if name == crate::os::SIGNALS_SPECIFIER {
            return Module::declare_def::<crate::os::OsSignalsModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        if name == crate::os::SYSINFO_SPECIFIER {
            return Module::declare_def::<crate::os::OsSysinfoModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        if name == crate::os::PROC_SPECIFIER {
            return Module::declare_def::<crate::os::OsProcModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-ssh", not(target_arch = "wasm32")))]
        if name == vaeljs_std::ssh::SPECIFIER {
            return Module::declare_def::<crate::ssh::SshModule, _>(ctx.clone(), name);
        }
        #[cfg(feature = "vael-template")]
        if name == crate::template::SPECIFIER {
            return Module::declare_def::<crate::template::TemplateModule, _>(ctx.clone(), name);
        }
        #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
        if name == crate::platform_os::darwin_plist::PLIST_SPECIFIER {
            return Module::declare_def::<crate::platform_os::darwin_plist::DarwinPlistModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
        if name == crate::platform_os::darwin::KEYCHAIN_SPECIFIER {
            return Module::declare_def::<crate::platform_os::darwin::DarwinKeychainModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
        if name == crate::platform_os::darwin::LAUNCHD_SPECIFIER {
            return Module::declare_def::<crate::platform_os::darwin::DarwinLaunchdModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
        if name == crate::platform_os::freebsd::JAILS_SPECIFIER {
            return Module::declare_def::<crate::platform_os::freebsd::FreeBsdJailsModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
        if name == crate::platform_os::freebsd::RC_SPECIFIER {
            return Module::declare_def::<crate::platform_os::freebsd::FreeBsdRcModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        if name == crate::platform_os::linux::KEYRING_SPECIFIER {
            return Module::declare_def::<crate::platform_os::linux::LinuxKeyringModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        if name == crate::platform_os::linux::LIBSECRET_SPECIFIER {
            return Module::declare_def::<crate::platform_os::linux::LinuxLibsecretModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        if name == crate::platform_os::linux::MOUNTS_SPECIFIER {
            return Module::declare_def::<crate::platform_os::linux::LinuxMountsModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        if name == crate::platform_os::linux::SYSTEMD_SPECIFIER {
            return Module::declare_def::<crate::platform_os::linux::LinuxSystemdModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
        if name == crate::platform_os::os_facades::KEYRING_SPECIFIER {
            return Module::declare_def::<crate::platform_os::os_facades::OsKeyringModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
        if name == crate::platform_os::os_facades::SERVICE_SPECIFIER {
            return Module::declare_def::<crate::platform_os::os_facades::OsServiceModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        if name == crate::platform_os::unix::RLIMIT_SPECIFIER {
            return Module::declare_def::<crate::platform_os::unix::UnixRlimitModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        if name == crate::platform_os::unix::SIGNALS_SPECIFIER {
            return Module::declare_def::<crate::platform_os::unix::UnixSignalsModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        if name == crate::platform_os::unix::USER_SPECIFIER {
            return Module::declare_def::<crate::platform_os::unix::UnixUserModule, _>(
                ctx.clone(),
                name,
            );
        }
        #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
        if name == crate::win32::PE_SPECIFIER {
            return Module::declare_def::<crate::win32::Win32PeModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        if name == crate::win32::ACCOUNTS_SPECIFIER {
            return Module::declare_def::<crate::win32::Win32AccountsModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        if name == crate::win32::CRED_SPECIFIER {
            return Module::declare_def::<crate::win32::Win32CredModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        if name == crate::win32::ENV_SPECIFIER {
            return Module::declare_def::<crate::win32::Win32EnvModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        if name == crate::win32::REGISTRY_SPECIFIER {
            return Module::declare_def::<crate::win32::Win32RegistryModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        if name == crate::win32::SCHEDULER_SPECIFIER {
            return Module::declare_def::<crate::win32::Win32SchedulerModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        if name == crate::win32::SERVICE_SPECIFIER {
            return Module::declare_def::<crate::win32::Win32ServiceModule, _>(ctx.clone(), name);
        }
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        if name == crate::win32::SHORTCUT_SPECIFIER {
            return Module::declare_def::<crate::win32::Win32ShortcutModule, _>(ctx.clone(), name);
        }
        #[cfg(any(
            feature = "vael-ansi",
            feature = "vael-assert",
            feature = "vael-chars",
            feature = "vael-concurrency",
            feature = "vael-console",
            feature = "vael-error",
            feature = "vael-fmt",
            feature = "vael-path",
            feature = "vael-resilience",
            feature = "vael-results",
            feature = "vael-slices",
            feature = "vael-strings",
            feature = "vael-test",
            feature = "vael-uuid",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        ))]
        if let Some(builtin) = vaeljs_builtins::module(name) {
            match builtin.specifier {
                #[cfg(feature = "vael-ansi")]
                vaeljs_builtins::ansi::SPECIFIER => {
                    return Module::declare(ctx.clone(), name, vaeljs_builtins::ansi::ESM_SOURCE);
                }
                #[cfg(feature = "vael-assert")]
                vaeljs_builtins::assert::SPECIFIER => {
                    return Module::declare(ctx.clone(), name, vaeljs_builtins::assert::ESM_SOURCE);
                }
                #[cfg(feature = "vael-chars")]
                vaeljs_builtins::chars::SPECIFIER => {
                    return Module::declare_def::<crate::chars::CharsModule, _>(ctx.clone(), name);
                }
                #[cfg(feature = "vael-concurrency")]
                vaeljs_builtins::concurrency::SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::concurrency::ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-log")]
                vaeljs_builtins::telemetry::LOG_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::telemetry::LOG_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-log")]
                vaeljs_builtins::telemetry::LOG_JSON_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::telemetry::LOG_JSON_ESM_SOURCE,
                    );
                }
                #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
                vaeljs_builtins::telemetry::LOG_FILE_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::telemetry::LOG_FILE_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-trace")]
                vaeljs_builtins::telemetry::TRACE_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::telemetry::TRACE_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-metrics")]
                vaeljs_builtins::telemetry::METRICS_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::telemetry::METRICS_ESM_SOURCE,
                    );
                }
                #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
                vaeljs_builtins::telemetry::OTEL_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::telemetry::OTEL_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-console")]
                vaeljs_builtins::console::SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::console::ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-error")]
                vaeljs_builtins::error::SPECIFIER => {
                    return Module::declare(ctx.clone(), name, vaeljs_builtins::error::ESM_SOURCE);
                }
                #[cfg(feature = "vael-fmt")]
                vaeljs_builtins::fmt::SPECIFIER => {
                    return Module::declare(ctx.clone(), name, vaeljs_builtins::fmt::ESM_SOURCE);
                }
                #[cfg(feature = "vael-fmt")]
                vaeljs_builtins::fmt::PRINTF_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::fmt::PRINTF_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-fmt")]
                vaeljs_builtins::fmt::INSPECT_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::fmt::INSPECT_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-fmt")]
                vaeljs_builtins::fmt::STRIP_ANSI_CODE_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::fmt::STRIP_ANSI_CODE_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-fmt")]
                vaeljs_builtins::fmt::BYTES_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::fmt::BYTES_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-fmt")]
                vaeljs_builtins::fmt::DURATION_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::fmt::DURATION_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-path")]
                vaeljs_builtins::path::SPECIFIER => {
                    return Module::declare(ctx.clone(), name, vaeljs_builtins::path::ESM_SOURCE);
                }
                #[cfg(feature = "vael-resilience")]
                vaeljs_builtins::resilience::SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::resilience::ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-resilience")]
                vaeljs_builtins::resilience::HTTP_SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::resilience::HTTP_ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-results")]
                vaeljs_builtins::results::SPECIFIER => {
                    return Module::declare(
                        ctx.clone(),
                        name,
                        vaeljs_builtins::results::ESM_SOURCE,
                    );
                }
                #[cfg(feature = "vael-slices")]
                vaeljs_builtins::slices::SPECIFIER => {
                    return Module::declare(ctx.clone(), name, vaeljs_builtins::slices::ESM_SOURCE);
                }
                #[cfg(feature = "vael-strings")]
                vaeljs_builtins::strings::SPECIFIER => {
                    return Module::declare_def::<crate::strings::StringsModule, _>(
                        ctx.clone(),
                        name,
                    );
                }
                #[cfg(feature = "vael-test")]
                vaeljs_builtins::test::SPECIFIER => {
                    return Module::declare(ctx.clone(), name, vaeljs_builtins::test::ESM_SOURCE);
                }
                #[cfg(feature = "vael-uuid")]
                vaeljs_builtins::uuid::SPECIFIER => {
                    return Module::declare_def::<crate::uuid::UuidModule, _>(ctx.clone(), name);
                }
                #[cfg(feature = "vael-uuid")]
                vaeljs_builtins::uuid::V4_SPECIFIER => {
                    return Module::declare_def::<crate::uuid::UuidV4Module, _>(ctx.clone(), name);
                }
                #[cfg(feature = "vael-uuid")]
                vaeljs_builtins::uuid::V7_SPECIFIER => {
                    return Module::declare_def::<crate::uuid::UuidV7Module, _>(ctx.clone(), name);
                }
                _ => {
                    return Err(Error::new_loading_message(
                        display_specifier(name),
                        "the shared built-in has no native binding in this build",
                    ));
                }
            }
        }

        if let Some(entry) = self.host_modules.find_by_specifier(name, Some(false)) {
            return Module::declare(ctx.clone(), name, entry.wrapper_source.as_str());
        }

        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if name == crate::npm_cjs::RUNTIME_SPECIFIER {
            let referrer = self
                .cjs_runtime_referrer
                .borrow()
                .clone()
                .unwrap_or_default();
            if !crate::npm_cjs::runtime_referrer_allowed(&referrer) {
                return Err(Error::new_loading_message(
                    display_specifier(name),
                    "access denied for internal CommonJS runtime",
                ));
            }
            return Module::declare_def::<crate::npm_cjs::CjsRuntimeModule, _>(ctx.clone(), name);
        }

        #[cfg(feature = "npm")]
        if is_github_pkg_referrer(name) {
            return self.load_github_pkg(ctx, name);
        }

        // Virtual `npm://` modules from verified CAS storage.
        #[cfg(feature = "npm")]
        if is_npm_referrer(name) {
            let url = Url::parse(name).map_err(|error| {
                Error::new_loading_message(display_specifier(name), error.to_string())
            })?;
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            if self.npm.npm_cjs() {
                return self.load_npm_cjs(ctx, name, &url);
            }
            let loaded = self
                .npm
                .load_module(&url)
                .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?;
            let source = match loaded.format {
                ModuleFormat::JavaScript => loaded.bytes,
                ModuleFormat::TypeScript => {
                    #[cfg(not(feature = "typescript"))]
                    {
                        return Err(Error::new_loading_message(
                            display_specifier(name),
                            "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file",
                        ));
                    }
                    #[cfg(feature = "typescript")]
                    {
                        check_ts_file_size(name, &loaded.bytes, self.max_ts_file_bytes)?;
                        let code = String::from_utf8(loaded.bytes).map_err(|_| {
                            Error::new_loading_message(
                                display_specifier(name),
                                "the TypeScript file is not valid UTF-8",
                            )
                        })?;
                        vaeljs_module_policy::typescript::strip(&url, code)
                            .map_err(|reason| {
                                Error::new_loading_message(display_specifier(name), reason)
                            })?
                            .into_bytes()
                    }
                }
            };
            let module = Module::declare(ctx.clone(), name, source)?;
            set_import_meta_url(&module, name)?;
            return Ok(module);
        }

        // Verified JSR modules and ordinary `https:` remote modules.
        #[cfg(all(feature = "npm", feature = "remote"))]
        if self.npm.is_locked_jsr_url(name)
            && let Some(bytes) = load_locked_jsr_bytes(&self.npm, name)?
        {
            let module = Module::declare(ctx.clone(), name, bytes)?;
            set_import_meta_url(&module, name)?;
            return Ok(module);
        }
        #[cfg(feature = "remote")]
        if !is_windows_drive_path(name)
            && let Ok(url) = Url::parse(name)
            && url.scheme() == "https"
        {
            let Some(remote) = &self.remote else {
                return Err(Error::new_loading_message(
                    display_specifier(name),
                    "remote module loading is disabled",
                ));
            };
            let source = if remote.is_jsr_candidate_str(name) {
                remote
                    .load_jsr(name)
                    .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?
            } else if let Some(prefetched) = remote.take_prefetched_https(name) {
                prefetched
            } else {
                remote
                    .load_https_direct(&url)
                    .map_err(|reason| Error::new_loading_message(display_specifier(name), reason))?
            };
            let module = Module::declare(ctx.clone(), name, source)?;
            set_import_meta_url(&module, name)?;
            return Ok(module);
        }

        // Virtual filesystem modules (never touches host `std::fs`).
        #[cfg(feature = "virtual-fs")]
        if let Some(vfs) = &self.virtual_fs {
            let path = Path::new(name);
            let format =
                module_format(path).map_err(|reason| Error::new_loading_message(name, reason))?;
            let bytes = vfs
                .borrow()
                .read_file(name, None)
                .map_err(|error| Error::new_loading_message(name, error.to_string()))?;
            let source = match format {
                ModuleFormat::JavaScript => bytes,
                ModuleFormat::TypeScript => {
                    #[cfg(not(feature = "typescript"))]
                    {
                        return Err(Error::new_loading_message(
                            name,
                            "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file",
                        ));
                    }
                    #[cfg(feature = "typescript")]
                    {
                        check_ts_file_size(name, &bytes, self.max_ts_file_bytes)?;
                        let specifier = virtual_file_url(name).ok_or_else(|| {
                            Error::new_loading_message(
                                name,
                                "the virtual path cannot be represented as a file URL",
                            )
                        })?;
                        let text = String::from_utf8(bytes).map_err(|_| {
                            Error::new_loading_message(
                                name,
                                "the TypeScript file is not valid UTF-8",
                            )
                        })?;
                        vaeljs_module_policy::typescript::strip(&specifier, text)
                            .map_err(|reason| Error::new_loading_message(name, reason))?
                            .into_bytes()
                    }
                }
            };
            let module = Module::declare(ctx.clone(), name, source)?;
            set_import_meta_url(&module, &local_meta_url(name))?;
            return Ok(module);
        }

        // Local filesystem modules.
        let path = Path::new(name);
        let format =
            module_format(path).map_err(|reason| Error::new_loading_message(name, reason))?;
        let source = match format {
            ModuleFormat::JavaScript => std::fs::read(path).map_err(|error| {
                Error::new_loading_message(name, format!("cannot read file: {error}"))
            })?,
            ModuleFormat::TypeScript => {
                #[cfg(not(feature = "typescript"))]
                {
                    return Err(Error::new_loading_message(
                        name,
                        "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file",
                    ));
                }
                #[cfg(feature = "typescript")]
                {
                    let specifier = path_to_file_url(path).map_err(|()| {
                        Error::new_loading_message(
                            name,
                            "the path cannot be represented as a file URL; use a UTF-8 path",
                        )
                    })?;
                    let text = std::fs::read_to_string(path).map_err(|error| {
                        Error::new_loading_message(name, format!("cannot read file: {error}"))
                    })?;
                    check_ts_file_size(name, text.as_bytes(), self.max_ts_file_bytes)?;
                    vaeljs_module_policy::typescript::strip(&specifier, text)
                        .map_err(|reason| Error::new_loading_message(name, reason))?
                        .into_bytes()
                }
            }
        };
        let module = Module::declare(ctx.clone(), name, source)?;
        set_import_meta_url(&module, &local_meta_url(name))?;
        Ok(module)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_candidates_use_the_importing_module_directory() {
        let path = candidate_path("/work/app/main.js", "./lib/greet.js").expect("candidate");
        assert_eq!(path, Path::new("/work/app/lib/greet.js"));
    }

    #[test]
    fn absolute_candidates_are_not_joined() {
        let path = candidate_path("/work/app/main.js", "/work/shared/greet.js").expect("candidate");
        assert_eq!(path, Path::new("/work/shared/greet.js"));
    }

    #[test]
    fn bare_specifiers_are_rejected() {
        let error = candidate_path("/work/app/main.js", "lodash").expect_err("bare specifier");
        let text = format!("{error:?}");
        assert!(text.contains("bare module specifiers"), "{text}");
    }

    #[test]
    fn windows_drive_paths_are_recognised() {
        assert!(is_windows_drive_path("C:\\work\\main.js"));
        assert!(is_windows_drive_path("c:/work/main.js"));
        assert!(!is_windows_drive_path("vael:assert"));
        assert!(!is_windows_drive_path("C:"));
    }

    #[test]
    fn local_referrer_recognizes_windows_paths_on_every_os() {
        assert!(is_local_referrer(r"\\?\C:\Users\app\direct.js"));
        assert!(is_local_referrer(r"\\?\UNC\server\share\app\direct.js"));
        assert!(is_local_referrer(r"C:\Users\app\direct.js"));
        assert!(is_local_referrer("C:/Users/app/direct.js"));
        assert!(is_local_referrer("c:/work/main.js"));
        assert!(is_windows_verbatim_path(r"\\?\C:\Users\app\direct.js"));
        assert!(!is_windows_verbatim_path(r"C:\Users\app\direct.js"));
        assert!(!is_local_referrer(""));
        for referrer in [
            "https://jsr.io/@std/assert/1.0.13/mod.ts",
            "http://example.com/a.js",
            "npm://registry.npmjs.org/pkg",
            "github-pkg://acme/widgets/mod.ts",
            "jsr:@std/assert@1.0.13",
            "jsr:@scope/pkg",
            "vael:foo",
            "node:fs",
        ] {
            assert!(!is_local_referrer(referrer), "{referrer}");
        }
        assert!(is_local_referrer("/foo/bar.js"));
        assert!(is_local_referrer("./bar.js"));
        assert!(is_local_referrer("file:///foo/bar.js"));
    }

    #[test]
    fn url_parse_rejects_verbatim_paths_and_treats_drive_paths_as_schemes() {
        assert!(Url::parse(r"\\?\C:\Users\app\direct.js").is_err());
        let drive = Url::parse(r"C:\Users\app\direct.js").expect("drive path parses as a URL");
        assert_ne!(drive.scheme(), "file");
        let slash = Url::parse("C:/Users/app/direct.js").expect("slash drive path parses as a URL");
        assert_ne!(slash.scheme(), "file");
    }

    #[cfg(all(feature = "virtual-fs", feature = "vael-os"))]
    #[test]
    fn virtual_fs_rejects_native_os_modules_at_both_resolve_and_load() {
        use rquickjs::loader::{Loader, Resolver};

        let rt = rquickjs::Runtime::new().expect("qjs runtime");
        let ctx = rquickjs::Context::full(&rt).expect("qjs context");
        let vfs = Rc::new(RefCell::new(
            crate::virtual_fs::VirtualFs::new(std::collections::BTreeMap::new())
                .expect("virtual fs"),
        ));
        #[cfg(feature = "npm")]
        let npm = Rc::new(crate::npm_loader::NpmLoader::new(
            crate::npm_loader::NpmOptions::new().with_enabled(false),
            None,
            None,
            None,
        ));

        let mut resolver = FileResolver::new(
            #[cfg(feature = "manifest")]
            None,
            #[cfg(feature = "remote")]
            None,
            #[cfg(feature = "npm")]
            Rc::clone(&npm),
            Some(Rc::clone(&vfs)),
            false,
            HostModuleTable::default(),
        );
        let mut loader = FileLoader::new(
            #[cfg(feature = "remote")]
            None,
            #[cfg(feature = "npm")]
            npm,
            Some(vfs),
            false,
            None,
            HostModuleTable::default(),
        );

        ctx.with(|ctx| {
            for spec in [
                "vael:os/proc",
                "VAEL:os/proc",
                "vael:os/release",
                "VAEL:os/release",
                "vael:os/signals",
                "VAEL:os/signals",
                "vael:os/sysinfo",
                "VAEL:os/sysinfo",
                "vael:os/user",
                "VAEL:os/user",
                "vael:darwin/keychain",
                "VAEL:darwin/keychain",
                "vael:darwin/launchd",
                "VAEL:darwin/launchd",
                "vael:freebsd/jails",
                "VAEL:freebsd/jails",
                "vael:freebsd/rc",
                "VAEL:freebsd/rc",
                "vael:linux/keyring",
                "VAEL:linux/keyring",
                "vael:linux/libsecret",
                "VAEL:linux/libsecret",
                "vael:linux/mounts",
                "VAEL:linux/mounts",
                "vael:linux/systemd",
                "VAEL:linux/systemd",
                "vael:os/keyring",
                "VAEL:os/keyring",
                "vael:os/service",
                "VAEL:os/service",
                "vael:unix/rlimit",
                "VAEL:unix/rlimit",
                "vael:unix/signals",
                "VAEL:unix/signals",
                "vael:unix/user",
                "VAEL:unix/user",
                "vael:win32/accounts",
                "VAEL:win32/accounts",
                "vael:win32/cred",
                "VAEL:win32/cred",
                "vael:win32/env",
                "VAEL:win32/env",
                "vael:win32/registry",
                "VAEL:win32/registry",
                "vael:win32/scheduler",
                "VAEL:win32/scheduler",
                "vael:win32/service",
                "VAEL:win32/service",
                "vael:win32/shortcut",
                "VAEL:win32/shortcut",
            ] {
                let res_err = resolver
                    .resolve(&ctx, "/main.js", spec, None)
                    .expect_err("resolve must reject native-only OS module in virtual-fs");
                assert!(
                    format!("{res_err:?}").contains("not available in virtual-fs mode"),
                    "unexpected resolve error for {spec}: {res_err:?}"
                );
                let load_err = loader
                    .load(&ctx, spec, None)
                    .expect_err("load must reject native-only OS module in virtual-fs");
                assert!(
                    format!("{load_err:?}").contains("not available in virtual-fs mode"),
                    "unexpected load error for {spec}: {load_err:?}"
                );
            }
        });
    }
}
