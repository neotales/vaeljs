//! Runtime permission state shared by the V8 `vael:*` and `node:*` host ops.
//!
//! One [`PermissionRuntimeState`] per isolate carries the tree-shared
//! `Arc<PermissionEngine>` (the same `Arc` is handed to every
//! `node:worker_threads` child, so a parent `revokeSync` narrows children
//! immediately) plus the startup working directory anchored at runtime
//! creation. Relative filesystem selectors are resolved against that anchor
//! and are never rebased by a later `chdir`.
//!
//! When the engine qualifies for the sealed unrestricted fast path the
//! cached flag short-circuits every check here with no event construction,
//! so default-open runtimes pay no permission dispatch cost.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use deno_core::OpState;
#[cfg(feature = "node-compat")]
use vaeljs_module_policy::permissions::CanonicalVfsPath;
#[cfg(feature = "node-compat")]
use vaeljs_module_policy::permissions::SysVerb;
use vaeljs_module_policy::permissions::{
    CanonicalPath, FileRole, FsVerb, Mode, Namespace, PermissionDenied, PermissionDetail,
    PermissionEngine, PermissionEvent, Phase, Verb,
};
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-config",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-trace",
    feature = "vael-metrics",
    feature = "vael-s3",
    all(feature = "vael-otel", not(target_arch = "wasm32"))
))]
use vaeljs_module_policy::permissions::{EnvPurpose, EnvStore, EnvVerb};
#[cfg(any(feature = "vael-env", feature = "node-compat"))]
use vaeljs_module_policy::permissions::{PermissionDomain, PermissionError, PermissionState};

/// Per-isolate permission state installed in `OpState` at assembly time.
pub(crate) struct PermissionRuntimeState {
    pub(crate) engine: Arc<PermissionEngine>,
    pub(crate) startup_cwd: PathBuf,
    unrestricted_fast_path: bool,
}

impl PermissionRuntimeState {
    pub(crate) fn new(engine: Arc<PermissionEngine>) -> Self {
        let unrestricted_fast_path = engine.is_unrestricted_fast_path();
        Self {
            engine,
            startup_cwd: startup_cwd(),
            unrestricted_fast_path,
        }
    }

    /// Whether the sealed unrestricted fast path applies. Cached at runtime
    /// creation: a fast-path engine is sealed with revocation disabled, so
    /// it can never stop qualifying later (revocation and hooks are both
    /// refused once sealed/locked).
    pub(crate) fn is_unrestricted_fast_path(&self) -> bool {
        self.unrestricted_fast_path
    }
}

/// Strips a Windows verbatim (`\\?\`) prefix from a canonicalized
/// path (`\\?\UNC\server\share` becomes `\\server\share`). Pure
/// lexical transform, duplicated here so this module needs no
/// `vaeljs-std` feature to compile.
fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    for (verbatim, unc) in [
        (r"\\?\UNC\", r"\\"),
        ("//?/UNC/", "//"),
        (r"\\?\", ""),
        ("//?/", ""),
    ] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            return PathBuf::from(format!("{unc}{rest}"));
        }
    }
    PathBuf::from(text.as_ref())
}

fn startup_cwd() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    // Windows `canonicalize` yields `\\?\`-verbatim paths (and
    // `\\?\UNC\server\share` for network roots); strip the prefix so
    // `CanonicalPath::resolve` sees ordinary absolute paths.
    strip_windows_verbatim_prefix(&std::fs::canonicalize(&cwd).unwrap_or(cwd))
}

/// The anchored startup cwd without an installed state (fallback helper).
pub(crate) fn startup_cwd_fallback() -> PathBuf {
    startup_cwd()
}

/// Returns the runtime's permission engine, or a process-wide closed
/// `deny_all` engine when no state was installed. Missing permission state
/// fails closed: a runtime assembled outside `Runtime::with_options` must
/// never silently become unrestricted.
pub(crate) fn engine_from_state(state: &OpState) -> Arc<PermissionEngine> {
    match state.try_borrow::<PermissionRuntimeState>() {
        Some(state) => Arc::clone(&state.engine),
        None => fallback_engine(),
    }
}

fn fallback_engine() -> Arc<PermissionEngine> {
    static ENGINE: std::sync::OnceLock<Arc<PermissionEngine>> = std::sync::OnceLock::new();
    Arc::clone(ENGINE.get_or_init(|| Arc::new(PermissionEngine::deny_all())))
}

fn event(origin: &str, operation: &str, detail: PermissionDetail) -> PermissionEvent {
    PermissionEvent {
        id: 0,
        step: 0,
        runtime_id: 0,
        origin: origin.to_owned(),
        operation: operation.to_owned(),
        mode: Mode::Sync,
        phase: Phase::Request,
        detail,
    }
}

/// Checks one environment effect. Callers must skip this entirely when the
/// runtime state reports the unrestricted fast path.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-config",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-trace",
    feature = "vael-metrics",
    feature = "vael-s3",
    all(feature = "vael-otel", not(target_arch = "wasm32"))
))]
pub(crate) fn check_env(
    engine: &PermissionEngine,
    verb: EnvVerb,
    key: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    let event = event(
        origin,
        operation,
        PermissionDetail::Env {
            verb,
            key: key.to_owned(),
            store: EnvStore::Process,
            purpose: EnvPurpose::Direct,
        },
    );
    engine.evaluate(&event)
}

fn fs_denied(verb: FsVerb, operation: &str) -> PermissionDenied {
    PermissionDenied {
        verb: Verb::Fs(verb),
        by: vaeljs_module_policy::permissions::DecisionBy::Rules,
        operation: operation.to_owned(),
    }
}

/// Resolves a guest host path into an anchored absolute `PathBuf` for
/// checked mode: rejects NUL bytes and any `..` component, anchors
/// relative paths against the canonical `base` (the startup cwd), and
/// walks every existing ancestor (plus the leaf unless
/// `follow_leaf_allowed`) rejecting symlink/reparse components. The
/// returned path is what Rust OS I/O must use — never the raw guest
/// string or the live OS cwd.
pub(crate) fn resolve_checked_host_path(
    base: &Path,
    raw_path: &str,
    verb: FsVerb,
    follow_leaf_allowed: bool,
    operation: &str,
) -> Result<PathBuf, PermissionDenied> {
    if raw_path.contains('\0') {
        return Err(fs_denied(verb, operation));
    }
    let raw = Path::new(raw_path);
    if raw
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(fs_denied(verb, operation));
    }
    let absolute = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        base.join(raw)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        if !matches!(component, Component::CurDir) {
            normalized.push(component.as_os_str());
        }
    }
    if normalized.as_os_str().is_empty() {
        normalized = absolute;
    }
    let components: Vec<Component<'_>> = normalized.components().collect();
    let mut current = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        current.push(component.as_os_str());
        let is_leaf = index + 1 == components.len();
        if is_leaf && follow_leaf_allowed {
            break;
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(fs_denied(verb, operation));
            }
            Ok(_) => {}
            // A nonexistent ancestor means deeper components cannot exist.
            Err(_) => break,
        }
    }
    Ok(normalized)
}

/// Resolves, anchors, symlink-checks, and policy-checks one host path,
/// returning the anchored absolute path for the subsequent OS I/O.
pub(crate) fn check_fs_host_checked(
    engine: &PermissionEngine,
    base: &Path,
    verb: FsVerb,
    path: &str,
    follow_leaf_allowed: bool,
    origin: &str,
    operation: &str,
) -> Result<PathBuf, PermissionDenied> {
    let resolved = resolve_checked_host_path(base, path, verb, follow_leaf_allowed, operation)?;
    let canonical = match CanonicalPath::resolve(&resolved.to_string_lossy(), base) {
        Ok(canonical) => canonical.as_str().to_owned(),
        Err(_) => return Err(fs_denied(verb, operation)),
    };
    check_fs_resolved(engine, verb, Namespace::Host, &canonical, origin, operation)?;
    Ok(resolved)
}

/// Checks one system-resource effect (for example `chdir` as
/// `SysVerb::Control` on resource `cwd`, action `chdir`).
#[cfg(feature = "node-compat")]
pub(crate) fn check_sys(
    engine: &PermissionEngine,
    verb: SysVerb,
    resource: &str,
    action: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    let event = event(
        origin,
        operation,
        PermissionDetail::Sys {
            verb,
            resource: resource.to_owned(),
            action: action.to_owned(),
            module: None,
            export_name: None,
        },
    );
    engine.evaluate(&event)
}

/// Queries the aggregate `env:list` state (no selector) used to decide
/// whether enumeration must fail closed with a denial.
#[cfg(any(feature = "vael-env", feature = "node-compat"))]
pub(crate) fn env_list_state(
    engine: &PermissionEngine,
    base: &Path,
) -> Result<PermissionState, PermissionError> {
    engine.query(
        PermissionDomain::Env,
        Some(Verb::Env(EnvVerb::List)),
        None,
        base,
    )
}

/// Whether enumeration must fail closed for lack of any `env:list`
/// permission: the aggregate state is denied, or the candidate key
/// universe is non-empty yet no candidate passes `List` (for example
/// an explicit deny-list over every key alongside a read grant). An
/// empty candidate universe defers to the aggregate state alone, so a
/// genuinely empty environment with a list grant still enumerates to
/// an empty result instead of throwing.
#[cfg(any(feature = "vael-env", feature = "node-compat"))]
pub(crate) fn env_list_gate_denied(
    engine: &PermissionEngine,
    base: &Path,
    candidates: &[String],
    origin: &str,
    operation: &str,
) -> bool {
    match env_list_state(engine, base) {
        Ok(PermissionState::Denied) | Err(_) => true,
        Ok(_) => {
            !candidates.is_empty()
                && !candidates
                    .iter()
                    .any(|key| check_env(engine, EnvVerb::List, key, origin, operation).is_ok())
        }
    }
}

/// Checks one virtual-filesystem effect. `path` must be an absolute `/`
/// VFS path (relative spellings are rooted at `/` for the check).
#[cfg(feature = "node-compat")]
pub(crate) fn check_fs_virtual(
    engine: &PermissionEngine,
    verb: FsVerb,
    path: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    let rooted = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let canonical = match CanonicalVfsPath::parse_absolute(&rooted) {
        Ok(canonical) => canonical.as_str().to_owned(),
        Err(_) => {
            return Err(PermissionDenied {
                verb: vaeljs_module_policy::permissions::Verb::Fs(verb),
                by: vaeljs_module_policy::permissions::DecisionBy::Rules,
                operation: operation.to_owned(),
            });
        }
    };
    check_fs_resolved(
        engine,
        verb,
        Namespace::Virtual,
        &canonical,
        origin,
        operation,
    )
}

/// Checks one npm-virtual-filesystem effect. A leading `/` (and the
/// `/__vael_npm__/` routing prefix used by the node facade) is stripped
/// before the canonical npm id is formed.
#[cfg(feature = "node-compat")]
pub(crate) fn check_fs_npm(
    engine: &PermissionEngine,
    verb: FsVerb,
    path: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    let trimmed = path.trim_start_matches('/');
    let canonical = trimmed
        .strip_prefix("__vael_npm__/")
        .unwrap_or(trimmed)
        .to_owned();
    check_fs_resolved(engine, verb, Namespace::Npm, &canonical, origin, operation)
}

fn check_fs_resolved(
    engine: &PermissionEngine,
    verb: FsVerb,
    namespace: Namespace,
    canonical_path: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    let event = event(
        origin,
        operation,
        PermissionDetail::Fs {
            verb,
            namespace,
            path: canonical_path.to_owned(),
            role: FileRole::Single,
            follow: false,
            via_handle: false,
        },
    );
    engine.evaluate(&event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_cwd_strips_windows_verbatim_prefix() {
        // Windows `canonicalize` yields `\\?\C:\...` (and
        // `\\?\UNC\server\share` for network roots); the anchored
        // startup cwd must be the plain spelling so
        // `CanonicalPath::resolve` matches ordinary absolute paths.
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\C:\Users\dev\work")),
            PathBuf::from(r"C:\Users\dev\work")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\UNC\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );
        assert!(
            !startup_cwd().to_string_lossy().contains(r"\\?\\"),
            "startup cwd must never carry a verbatim prefix"
        );
    }
}
