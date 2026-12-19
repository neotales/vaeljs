//! Runtime permission state shared by the QuickJS `vael:*` and `node:*`
//! host adapters.
//!
//! The tree-shared `Arc<PermissionEngine>` lives on [`crate::vael::VaelState`]
//! (the identical `Arc` is handed to every `node:worker_threads` child, so
//! a parent `revokeSync` narrows children immediately) together with the
//! startup working directory anchored at runtime creation. On the sealed
//! `allow_all` fast path every helper here short-circuits with no event
//! construction.
#![allow(dead_code)]

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rquickjs::Ctx;
use vaeljs_module_policy::permissions::{
    CanonicalPath, CanonicalVfsPath, EnvPurpose, EnvStore, EnvVerb, FileRole, FsVerb, Mode,
    Namespace, PermissionDenied, PermissionDetail, PermissionDomain, PermissionEngine,
    PermissionError, PermissionEvent, PermissionState, Phase, SysVerb, Verb,
};

/// A cloned snapshot of the permission-relevant runtime state.
#[derive(Clone)]
pub(crate) struct PermSnapshot {
    pub(crate) engine: Arc<PermissionEngine>,
    pub(crate) cwd: std::path::PathBuf,
    pub(crate) fast_path: bool,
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

pub(crate) fn startup_cwd_canonical() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    // Windows `canonicalize` yields `\\?\`-verbatim paths (and
    // `\\?\UNC\server\share` for network roots); strip the prefix so
    // `CanonicalPath::resolve` sees ordinary absolute paths.
    strip_windows_verbatim_prefix(&std::fs::canonicalize(&cwd).unwrap_or(cwd))
}

/// Returns the installed permission snapshot, falling back to a closed
/// `deny_all` engine when no `VaelState` is present. Missing permission
/// state fails closed: a runtime assembled outside
/// `Runtime::with_options` must never silently become unrestricted.
pub(crate) fn snapshot(ctx: &Ctx<'_>) -> PermSnapshot {
    match ctx.userdata::<crate::vael::VaelState>() {
        Some(state) => PermSnapshot {
            engine: Arc::clone(&state.permissions),
            cwd: state.permission_cwd.clone(),
            fast_path: state.permission_fast_path,
        },
        None => PermSnapshot {
            engine: fallback_engine(),
            cwd: startup_cwd_canonical(),
            fast_path: false,
        },
    }
}

/// Returns the snapshot from a `NodeCompatState`-only context, if any.
pub(crate) fn snapshot_from_node_state(ctx: &Ctx<'_>) -> Option<PermSnapshot> {
    if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
        return Some(PermSnapshot {
            engine: Arc::clone(&state.permissions),
            cwd: state.permission_cwd.clone(),
            fast_path: state.permission_fast_path,
        });
    }
    #[cfg(feature = "node-compat")]
    {
        ctx.userdata::<crate::node_compat::NodeCompatState>()
            .map(|state| PermSnapshot {
                engine: Arc::clone(&state.permissions),
                cwd: state.permission_cwd.clone(),
                fast_path: state.permission_fast_path,
            })
    }
    #[cfg(not(feature = "node-compat"))]
    {
        None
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

/// Checks one environment effect against a snapshot.
pub(crate) fn check_env_snapshot(
    snap: &PermSnapshot,
    verb: EnvVerb,
    key: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    if snap.fast_path {
        return Ok(());
    }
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
    snap.engine.evaluate(&event)
}

fn denied(verb: FsVerb, operation: &str) -> PermissionDenied {
    PermissionDenied {
        verb: vaeljs_module_policy::permissions::Verb::Fs(verb),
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
        return Err(denied(verb, operation));
    }
    let raw = Path::new(raw_path);
    if raw
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(denied(verb, operation));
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
                return Err(denied(verb, operation));
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Ok(normalized)
}

/// Resolves, anchors, symlink-checks, and policy-checks one host path,
/// returning the anchored absolute path for the subsequent OS I/O.
pub(crate) fn check_fs_host_snapshot_checked(
    snap: &PermSnapshot,
    verb: FsVerb,
    path: &str,
    follow_leaf_allowed: bool,
    origin: &str,
    operation: &str,
) -> Result<PathBuf, PermissionDenied> {
    if snap.fast_path {
        return Ok(PathBuf::from(path));
    }
    let resolved =
        resolve_checked_host_path(&snap.cwd, path, verb, follow_leaf_allowed, operation)?;
    let canonical = match CanonicalPath::resolve(&resolved.to_string_lossy(), &snap.cwd) {
        Ok(canonical) => canonical.as_str().to_owned(),
        Err(_) => return Err(denied(verb, operation)),
    };
    check_fs_resolved(snap, verb, Namespace::Host, &canonical, origin, operation)?;
    Ok(resolved)
}

/// Checks one host-filesystem effect after resolving `path` against the
/// snapshot's anchored startup cwd. Checked resolution rejects `..`, NUL
/// bytes, and symlink leaves.
pub(crate) fn check_fs_host_snapshot(
    snap: &PermSnapshot,
    verb: FsVerb,
    path: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    if snap.fast_path {
        return Ok(());
    }
    check_fs_host_snapshot_checked(snap, verb, path, false, origin, operation).map(|_| ())
}

/// Checks one system-resource effect against a snapshot (for example
/// `chdir` as `SysVerb::Control` on resource `cwd`, action `chdir`).
pub(crate) fn check_sys_snapshot(
    snap: &PermSnapshot,
    verb: SysVerb,
    resource: &str,
    action: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    if snap.fast_path {
        return Ok(());
    }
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
    snap.engine.evaluate(&event)
}

/// Queries the aggregate `env:list` state (no selector) used to decide
/// whether enumeration must fail closed with a denial.
pub(crate) fn env_list_state_snapshot(
    snap: &PermSnapshot,
) -> Result<PermissionState, PermissionError> {
    snap.engine.query(
        PermissionDomain::Env,
        Some(Verb::Env(EnvVerb::List)),
        None,
        &snap.cwd,
    )
}

/// Whether enumeration must fail closed for lack of any `env:list`
/// permission: the aggregate state is denied, or the candidate key
/// universe is non-empty yet no candidate passes `List` (for example
/// an explicit deny-list over every key alongside a read grant). An
/// empty candidate universe defers to the aggregate state alone, so a
/// genuinely empty environment with a list grant still enumerates to
/// an empty result instead of throwing.
pub(crate) fn env_list_gate_denied_snapshot(
    snap: &PermSnapshot,
    candidates: &[String],
    origin: &str,
    operation: &str,
) -> bool {
    match env_list_state_snapshot(snap) {
        Ok(PermissionState::Denied) | Err(_) => true,
        Ok(_) => {
            !candidates.is_empty()
                && !candidates.iter().any(|key| {
                    check_env_snapshot(snap, EnvVerb::List, key, origin, operation).is_ok()
                })
        }
    }
}

/// Checks one virtual-filesystem effect.
pub(crate) fn check_fs_virtual_snapshot(
    snap: &PermSnapshot,
    verb: FsVerb,
    path: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    if snap.fast_path {
        return Ok(());
    }
    let rooted = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let canonical = match CanonicalVfsPath::parse_absolute(&rooted) {
        Ok(canonical) => canonical.as_str().to_owned(),
        Err(_) => return Err(denied(verb, operation)),
    };
    check_fs_resolved(
        snap,
        verb,
        Namespace::Virtual,
        &canonical,
        origin,
        operation,
    )
}

/// Checks one npm-virtual-filesystem effect.
pub(crate) fn check_fs_npm_snapshot(
    snap: &PermSnapshot,
    verb: FsVerb,
    path: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    if snap.fast_path {
        return Ok(());
    }
    let trimmed = path.trim_start_matches('/');
    let canonical = trimmed
        .strip_prefix("__vael_npm__/")
        .unwrap_or(trimmed)
        .to_owned();
    check_fs_resolved(snap, verb, Namespace::Npm, &canonical, origin, operation)
}

fn check_fs_resolved(
    snap: &PermSnapshot,
    verb: FsVerb,
    namespace: Namespace,
    canonical_path: &str,
    origin: &str,
    operation: &str,
) -> Result<(), PermissionDenied> {
    check_fs_engine(
        &snap.engine,
        verb,
        namespace,
        canonical_path,
        origin,
        operation,
    )
}

fn check_fs_engine(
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
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\C:\Users\dev\work")),
            PathBuf::from(r"C:\Users\dev\work")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\UNC\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );
        assert!(
            !startup_cwd_canonical().to_string_lossy().contains(r"\\?\\"),
            "startup cwd must never carry a verbatim prefix"
        );
    }
}
