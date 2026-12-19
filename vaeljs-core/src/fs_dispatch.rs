//! Owned, engine-free filesystem work. Locks protect bookkeeping only; leases
//! and directory cursors leave their maps before potentially blocking I/O.
#![forbid(unsafe_code)]

use deno_core::serde::Deserialize;
use deno_core::serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};
use vaeljs_std::fs::*;

const STAGING_LIMIT: usize = 32 * 1024 * 1024;
const SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn too_large() -> FsError {
    FsError::TooLarge {
        limit: STAGING_LIMIT as u64,
        actual: None,
    }
}
fn native_io(error: std::io::Error) -> FsError {
    // Directory streaming is the only std I/O seam missing from the shared API.
    match error.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound { source: error },
        std::io::ErrorKind::PermissionDenied => FsError::PermissionDenied { source: error },
        std::io::ErrorKind::NotADirectory => FsError::NotADirectory { source: error },
        _ => FsError::Io {
            reason: "filesystem operation failed".into(),
            source: Some(error),
        },
    }
}

#[derive(Default, Deserialize)]
#[serde(default, crate = "deno_core::serde")]
pub(super) struct Request {
    pub path: String,
    pub to: String,
    pub options: Value,
    pub mode: u32,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub len: u64,
    pub length: usize,
    pub position: f64,
    pub atime: f64,
    pub mtime: f64,
    pub mask: Option<u32>,
    pub cursor: u32,
    pub limit: usize,
    pub exclusive: Option<bool>,
    #[serde(rename = "streamWrite")]
    pub stream_write: bool,
    #[serde(skip)]
    pub data: Vec<u8>,
    /// Worker-side whole-file read. Sync reads leave this false and reject FIFOs.
    #[serde(skip)]
    pub allow_fifo: bool,
}
impl Request {
    fn boolean(&self, key: &str, default: bool) -> bool {
        self.options[key].as_bool().unwrap_or(default)
    }
    fn mode(&self) -> Option<u32> {
        self.options["mode"].as_u64().map(|value| value as u32)
    }
    /// `maxBytes` when it is a non-negative integer.
    ///
    /// `serde_v8` stores JS integers above `u32::MAX` as `f64`. `Number::as_u64`
    /// is `None` for those, so a present limit must also be read from an exact
    /// non-negative float. A present value that is not an integer stays `None`
    /// here; [`Self::allow_unbounded`] still treats the key as specified.
    fn max_bytes(&self) -> Option<u64> {
        let value = self.options.get("maxBytes")?;
        if let Some(n) = value.as_u64() {
            return Some(n);
        }
        let n = value.as_f64()?;
        if n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n <= SAFE_INTEGER as f64 {
            Some(n as u64)
        } else {
            None
        }
    }
    /// True when the request object carries a `maxBytes` key, including a
    /// float, a non-integer, or any other present value.
    fn specifies_max_bytes(&self) -> bool {
        self.options.get("maxBytes").is_some()
    }
    pub fn staged(&self, op: &str, token: u32, input_len: usize) -> (usize, bool) {
        match (token, op) {
            // Incremental reservation. Concurrent default `readFile()` calls
            // must not each pin the whole cap. An unbounded read may grow past
            // the cap later, and only after it has actually done so.
            (0, "readFile" | "readTextFile") => (0, true),
            (_, "read" | "readAt") => (self.length, self.length != 0),
            _ => (input_len, input_len != 0),
        }
    }
    /// True when this whole-file read omitted `maxBytes` and may grow past the
    /// staging cap once it is the sole buffered job.
    ///
    /// Any present `maxBytes` value, including a large safe integer stored as
    /// an `f64`, keeps the read bounded. A parse failure must not look like an
    /// omitted limit.
    pub fn allow_unbounded(&self, op: &str) -> bool {
        matches!(op, "readFile" | "readTextFile") && !self.specifies_max_bytes()
    }
    pub fn position(&self) -> Result<u64, FsError> {
        let position = self.position;
        if !position.is_finite()
            || position.fract() != 0.0
            || position < 0.0
            || position > SAFE_INTEGER as f64
        {
            return Err(FsError::InvalidArgument {
                reason: "position must be a non-negative safe integer",
            });
        }
        Ok(position as u64)
    }
    fn open_options(&self) -> OpenHandleOptions {
        OpenHandleOptions {
            read: self.boolean("read", true),
            write: self.boolean("write", false),
            append: self.boolean("append", false),
            truncate: self.boolean("truncate", false),
            create: self.boolean("create", false),
            create_new: self.boolean("createNew", false),
            mode: self.mode(),
        }
    }
    fn temp_options(&self) -> MakeTempOptions {
        MakeTempOptions {
            dir: self.options["dir"].as_str().map(PathBuf::from),
            prefix: self.options["prefix"].as_str().unwrap_or("").into(),
            suffix: self.options["suffix"].as_str().unwrap_or("").into(),
        }
    }
}

pub(super) enum Output {
    Unit,
    Json(Value),
    Bytes(Vec<u8>),
}

/// Directory entry source: streaming on the unrestricted fast path,
/// materialized from the pinned no-follow descriptor in checked mode.
enum EntrySource {
    Streaming(std::fs::ReadDir),
    Pinned(std::vec::IntoIter<vaeljs_std::fs::DirEntry>),
}

impl EntrySource {
    fn next_entry(&mut self) -> Option<Result<vaeljs_std::fs::DirEntry, FsError>> {
        match self {
            EntrySource::Streaming(reader) => reader.next().map(|item| {
                let item = item.map_err(native_io)?;
                let name = item
                    .file_name()
                    .into_string()
                    .map_err(|_| FsError::InvalidUtf8 {
                        reason: "invalid directory name encoding",
                    })?;
                let kind = item.file_type().map_err(native_io)?;
                Ok(vaeljs_std::fs::DirEntry {
                    name,
                    is_file: kind.is_file(),
                    is_directory: kind.is_dir(),
                    is_symlink: kind.is_symlink(),
                })
            }),
            EntrySource::Pinned(iter) => iter.next().map(Ok),
        }
    }
}

struct Cursor {
    entries: EntrySource,
    remaining: usize,
    /// Anchored authorized directory path, rechecked on every read.
    path: String,
    /// Whether `Read` on the directory was granted at open time; when
    /// true, later reads also recheck `Read` (revocation throws), while
    /// list-only opens are not retroactively required to hold `Read`.
    granted_read: bool,
    _reservation: FileReservation,
}

/// Walk entry source: lazy `NativeWalk` on the unrestricted fast
/// path; eager pinned-descriptor materialization in checked mode
/// (the pinned root is retained through the traversal instead of a
/// pathname handed to a lazy path-based walk).
enum WalkSource {
    Native(Box<NativeWalk>),
    Pinned {
        entries: std::collections::VecDeque<vaeljs_std::fs::WalkEntry>,
        last_dir: Option<String>,
    },
}

/// True when `path` is strictly below directory `dir`.
fn is_descendant_path(path: &str, dir: &str) -> bool {
    if dir == "/" || dir == "\\" {
        return path.starts_with(dir) && path != dir;
    }
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
}

struct WalkCursor {
    source: WalkSource,
    pending_error: Option<FsError>,
    /// Anchored authorized walk root, rechecked on every read.
    path: String,
    /// Whether `Read` on the root was granted at open time (see `Cursor`).
    granted_read: bool,
    _reservation: FileReservation,
}

/// Authorized path/mode captured at open time for retained-handle rechecks.
#[derive(Clone)]
struct HandlePerm {
    path: String,
    read: bool,
    write: bool,
}

#[derive(Default)]
struct State {
    next_token: u32,
    next_walk: u32,
    ids: HashMap<u32, FileHandleId>,
    handles: HashMap<u32, HandlePerm>,
    cursors: HashMap<u32, Cursor>,
    walks: HashMap<u32, WalkCursor>,
    dispatches: usize,
    buffer_jobs: usize,
    staged: usize,
    exclusive: bool,
    cancellations: HashMap<u32, Arc<AtomicBool>>,
    shutdown: bool,
}
struct PermConfig {
    engine: Arc<vaeljs_module_policy::permissions::PermissionEngine>,
    startup_cwd: PathBuf,
    unrestricted_fast_path: bool,
}

pub(super) struct Backend {
    pub table: Arc<FileResourceTable>,
    state: Mutex<State>,
    pub context: ProcessFsContext,
    permissions: Mutex<PermConfig>,
    unrestricted_fast_path: AtomicBool,
}
impl Backend {
    pub fn new() -> Self {
        Self {
            table: Arc::new(FileResourceTable::new()),
            state: Mutex::new(State::default()),
            context: ProcessFsContext::new(super::is_worker()),
            // Fail closed until assembly installs the runtime engine via
            // `set_permissions` (always called before guest code runs).
            permissions: Mutex::new(PermConfig {
                engine: Arc::new(vaeljs_module_policy::permissions::PermissionEngine::deny_all()),
                startup_cwd: crate::perm_state::startup_cwd_fallback(),
                unrestricted_fast_path: false,
            }),
            unrestricted_fast_path: AtomicBool::new(false),
        }
    }
    /// Installs the runtime permission engine and anchored startup cwd.
    /// Called once at assembly, before guest code runs.
    pub fn set_permissions(
        &self,
        engine: Arc<vaeljs_module_policy::permissions::PermissionEngine>,
        startup_cwd: PathBuf,
    ) {
        let unrestricted_fast_path = engine.is_unrestricted_fast_path();
        *lock(&self.permissions) = PermConfig {
            engine,
            startup_cwd,
            unrestricted_fast_path,
        };
        self.unrestricted_fast_path
            .store(unrestricted_fast_path, Ordering::Release);
    }
    fn is_fast_path(&self) -> bool {
        if self.unrestricted_fast_path.load(Ordering::Acquire) {
            return true;
        }
        lock(&self.permissions).unrestricted_fast_path
    }
    fn check_one(
        &self,
        verb: vaeljs_module_policy::permissions::FsVerb,
        path: &str,
        op: &str,
    ) -> Result<(), FsError> {
        self.check_one_resolved(
            verb,
            path,
            op,
            matches!(op, "lstat" | "readlink" | "rm" | "unlink" | "emptyDir"),
        )
        .map(|_| ())
    }
    /// Resolves, anchors, symlink-checks, and policy-checks one path.
    /// Returns the anchored absolute path the OS I/O must use. On the
    /// restricted fast path this is a no-op returning the raw guest path.
    fn check_one_resolved(
        &self,
        verb: vaeljs_module_policy::permissions::FsVerb,
        path: &str,
        op: &str,
        follow_leaf_allowed: bool,
    ) -> Result<PathBuf, FsError> {
        if self.unrestricted_fast_path.load(Ordering::Acquire) {
            return Ok(PathBuf::from(path));
        }
        let config = lock(&self.permissions);
        if config.unrestricted_fast_path {
            return Ok(PathBuf::from(path));
        }
        crate::perm_state::check_fs_host_checked(
            &config.engine,
            &config.startup_cwd,
            verb,
            path,
            follow_leaf_allowed,
            "vael:fs",
            op,
        )
        .map_err(|denied| FsError::PolicyDenied {
            verb: denied.verb.name(),
        })
    }
    fn policy_denied(verb: vaeljs_module_policy::permissions::FsVerb) -> FsError {
        FsError::PolicyDenied {
            verb: vaeljs_module_policy::permissions::Verb::Fs(verb).name(),
        }
    }
    /// Whether a directory/walk child entry may be disclosed in checked
    /// mode: `List` on the child, plus `Read` for non-directory metadata.
    fn entry_visible(&self, child: &str, is_directory: bool, op: &str) -> bool {
        use vaeljs_module_policy::permissions::FsVerb;
        if self.is_fast_path() {
            return true;
        }
        if self.check_one(FsVerb::List, child, op).is_err() {
            return false;
        }
        is_directory || self.check_one(FsVerb::Read, child, op).is_ok()
    }
    /// Builds the permission predicate threaded into checked pinned
    /// traversals: every entry the traversal opens/copies/removes is
    /// authorized through the live engine at that moment.
    fn checked_authorize<'a>(
        &'a self,
        op: &'a str,
    ) -> impl FnMut(&Path, CheckedFsVerb, bool) -> Result<(), FsError> + 'a {
        use vaeljs_module_policy::permissions::FsVerb;
        move |path, verb, _is_directory| {
            let fs_verb = match verb {
                CheckedFsVerb::Read => FsVerb::Read,
                CheckedFsVerb::List => FsVerb::List,
                CheckedFsVerb::Write => FsVerb::Write,
                CheckedFsVerb::Remove => FsVerb::Remove,
                CheckedFsVerb::Metadata => FsVerb::Metadata,
                CheckedFsVerb::Link => FsVerb::Link,
                CheckedFsVerb::Watch => FsVerb::Watch,
            };
            self.check_one(fs_verb, &path.to_string_lossy(), op)
        }
    }
    /// Directory `renameat` relocates a whole subtree atomically, so
    /// per-descendant authorization during the move itself is
    /// impossible. Fail closed unless the engine query proves the
    /// entire source tree uniformly granted: any `Conditional` scope
    /// (e.g. a narrower deny inside the tree, or an unresolved
    /// authorizer) cannot be authorized atomically with `renameat`.
    fn ensure_directory_rename_atomic(&self, src: &str) -> Result<(), FsError> {
        use vaeljs_module_policy::permissions::{FsVerb, PermissionDomain, PermissionState};
        if self.is_fast_path() {
            return Ok(());
        }
        let src_path = Path::new(src);
        let Ok(meta) = std::fs::symlink_metadata(src_path) else {
            return Ok(());
        };
        if !meta.is_dir() {
            return Ok(());
        }
        let config = lock(&self.permissions);
        let selector = format!("tree:{}", src_path.to_string_lossy());
        match config.engine.query(
            PermissionDomain::Fs,
            None,
            Some(&selector),
            &config.startup_cwd,
        ) {
            Ok(PermissionState::Granted) => Ok(()),
            _ => Err(Self::policy_denied(FsVerb::Remove)),
        }
    }
    /// Pre-authorizes every descendant of a recursive source tree before
    /// any mutation, refusing symlinks and denied descendants.
    fn prewalk_tree(
        &self,
        src: &str,
        dest: Option<&str>,
        _op: &str,
        check_src: &dyn Fn(&Self, &std::path::Path, bool) -> Result<(), FsError>,
        check_dest: &dyn Fn(&Self, &std::path::Path, bool) -> Result<(), FsError>,
    ) -> Result<(), FsError> {
        if self.is_fast_path() {
            return Ok(());
        }
        let src_path = PathBuf::from(src);
        let Ok(meta) = std::fs::symlink_metadata(&src_path) else {
            return Ok(());
        };
        if !meta.is_dir() {
            return Ok(());
        }
        let mut stack = vec![src_path.clone()];
        while let Some(dir) = stack.pop() {
            // Enumerate from the pinned no-follow descriptor so a
            // swapped-in ancestor cannot redirect the authorization
            // scan itself; the mutations that follow re-pin every
            // level again.
            let entries = read_dir_checked_nofollow(&dir)?;
            for entry in entries {
                if entry.is_symlink {
                    // Refuse symlinked descendants in checked recursive ops.
                    return Err(Self::policy_denied(
                        vaeljs_module_policy::permissions::FsVerb::Read,
                    ));
                }
                let child = dir.join(&entry.name);
                let is_dir = entry.is_directory;
                check_src(self, &child, is_dir)?;
                if let Some(dest_root) = dest {
                    let rel = child.strip_prefix(&src_path).unwrap_or(&child);
                    let counterpart = Path::new(dest_root).join(rel);
                    check_dest(self, &counterpart, is_dir)?;
                }
                if is_dir {
                    stack.push(child);
                }
            }
        }
        Ok(())
    }
    /// Permission gate evaluated before any filesystem I/O for `op`.
    /// In checked mode it also rewrites `r.path`/`r.to` to the anchored
    /// resolved absolute paths so subsequent OS I/O never uses the raw
    /// guest string or the live OS cwd.
    fn check_op(&self, op: &str, r: &mut Request) -> Result<(), FsError> {
        use vaeljs_module_policy::permissions::FsVerb;
        // Resolve one path field through the checked resolver.
        macro_rules! resolve_field {
            ($field:expr, $verb:expr, $follow:expr) => {{
                let resolved = self.check_one_resolved($verb, &$field, op, $follow)?;
                $field = resolved.to_string_lossy().into_owned();
            }};
        }
        match op {
            "cwd" | "uid" | "gid" | "umask" => Ok(()),
            "directoryRead" | "directoryClose" | "walkRead" | "walkSkip" | "walkClose" => Ok(()),
            "readFile" | "readTextFile" | "stat" | "isDir" | "isFile" | "realpath" => {
                resolve_field!(r.path, FsVerb::Read, false);
                Ok(())
            }
            "lstat" | "readlink" => {
                resolve_field!(r.path, FsVerb::Read, true);
                Ok(())
            }
            "directoryOpen" | "walkOpen" => {
                resolve_field!(r.path, FsVerb::List, false);
                Ok(())
            }
            "writeFile" | "writeTextFile" | "writeFileAtomic" | "mkdir" | "ensureDir"
            | "ensureFile" => {
                resolve_field!(r.path, FsVerb::Write, false);
                Ok(())
            }
            "mktemp" | "mkdtemp" => {
                let dir = r.options["dir"].as_str().unwrap_or(&r.path).to_owned();
                let resolved = self.check_one_resolved(FsVerb::Write, &dir, op, false)?;
                if r.options["dir"].as_str().is_some() {
                    r.options["dir"] = resolved.to_string_lossy().into_owned().into();
                } else {
                    r.path = resolved.to_string_lossy().into_owned();
                }
                Ok(())
            }
            "open" | "create" => {
                let options = r.open_options();
                if options.read {
                    resolve_field!(r.path, FsVerb::Read, false);
                }
                if options.write || options.append || options.truncate || options.create {
                    resolve_field!(r.path, FsVerb::Write, false);
                }
                if !options.read
                    && !(options.write || options.append || options.truncate || options.create)
                {
                    // Contradictory flags are refused by the table layer;
                    // fail closed here rather than skipping the gate.
                    resolve_field!(r.path, FsVerb::Read, false);
                }
                Ok(())
            }
            "chmod" | "chown" | "utimes" => {
                resolve_field!(r.path, FsVerb::Metadata, false);
                Ok(())
            }
            "truncate" => {
                resolve_field!(r.path, FsVerb::Write, false);
                self.check_one(FsVerb::Metadata, &r.path, op)
            }
            "rm" | "emptyDir" => {
                resolve_field!(r.path, FsVerb::Remove, true);
                if r.boolean("recursive", false) || op == "emptyDir" {
                    let root = r.path.clone();
                    self.prewalk_tree(
                        &root,
                        None,
                        op,
                        &|backend, child, _is_dir| {
                            backend
                                .check_one(FsVerb::Remove, &child.to_string_lossy(), op)
                                .map(|_| ())
                        },
                        &|_, _, _| Ok(()),
                    )?;
                }
                Ok(())
            }
            "rename" | "move" => {
                resolve_field!(r.path, FsVerb::Read, true);
                let src = r.path.clone();
                resolve_field!(r.to, FsVerb::Write, true);
                let dest = r.to.clone();
                self.check_one(FsVerb::Remove, &src, op)?;
                self.check_one(FsVerb::Remove, &dest, op)?;
                // Both `move` and `rename` of a directory pre-authorize
                // every descendant before any mutation.
                self.prewalk_tree(
                    &src,
                    Some(&dest),
                    op,
                    &|backend, child, _is_dir| {
                        backend
                            .check_one(FsVerb::Read, &child.to_string_lossy(), op)
                            .map(|_| ())?;
                        backend.check_one(FsVerb::Remove, &child.to_string_lossy(), op)
                    },
                    &|backend, child, _is_dir| {
                        backend.check_one(FsVerb::Write, &child.to_string_lossy(), op)
                    },
                )?;
                // A directory subtree can only move via `renameat` if
                // the whole scope is provably granted (see
                // `ensure_directory_rename_atomic`).
                self.ensure_directory_rename_atomic(&src)?;
                Ok(())
            }
            "copyFile" => {
                resolve_field!(r.path, FsVerb::Read, false);
                resolve_field!(r.to, FsVerb::Write, false);
                if r.boolean("overwrite", false) {
                    self.check_one(FsVerb::Remove, &r.to, op)?;
                }
                Ok(())
            }
            "cp" => {
                resolve_field!(r.path, FsVerb::Read, false);
                resolve_field!(r.to, FsVerb::Write, false);
                let src = r.path.clone();
                let dest = r.to.clone();
                self.prewalk_tree(
                    &src,
                    Some(&dest),
                    op,
                    &|backend, child, is_dir| {
                        if is_dir {
                            backend.check_one(FsVerb::List, &child.to_string_lossy(), op)?;
                        }
                        backend.check_one(FsVerb::Read, &child.to_string_lossy(), op)
                    },
                    &|backend, child, _is_dir| {
                        backend.check_one(FsVerb::Write, &child.to_string_lossy(), op)
                    },
                )
            }
            "link" | "ensureLink" => {
                resolve_field!(r.path, FsVerb::Read, false);
                self.check_one(FsVerb::Link, &r.path, op)?;
                resolve_field!(r.to, FsVerb::Link, false);
                Ok(())
            }
            "symlink" | "ensureSymlink" => {
                // Destination: Link verb on the anchored link path.
                resolve_field!(r.to, FsVerb::Link, false);
                if self.is_fast_path() {
                    return Ok(());
                }
                // Target: resolved against the link's parent directory,
                // checked for Read + Link, rejecting `..` and NUL.
                let target = r.path.clone();
                let parent = PathBuf::from(&r.to)
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("/"));
                let target_abs = if Path::new(&target).is_absolute() {
                    target.clone()
                } else {
                    parent.join(&target).to_string_lossy().into_owned()
                };
                // `base` is irrelevant: target_abs is already anchored.
                let base = parent.clone();
                let resolved_target = crate::perm_state::resolve_checked_host_path(
                    &base,
                    &target_abs,
                    FsVerb::Read,
                    false,
                    op,
                )
                .map_err(|denied| FsError::PolicyDenied {
                    verb: denied.verb.name(),
                })?;
                let target_str = resolved_target.to_string_lossy().into_owned();
                self.check_one(FsVerb::Read, &target_str, op)?;
                self.check_one(FsVerb::Link, &target_str, op)?;
                Ok(())
            }
            _ => {
                if self.is_fast_path() {
                    Ok(())
                } else {
                    Err(Self::policy_denied(FsVerb::Read))
                }
            }
        }
    }
    /// Rechecks a retained open handle against the live engine on every
    /// operation other than close. No-op on the fast path.
    pub(super) fn check_handle(&self, token: u32, op: &str) -> Result<(), FsError> {
        use vaeljs_module_policy::permissions::FsVerb;
        if self.is_fast_path() || op == "close" {
            return Ok(());
        }
        let info = { lock(&self.state).handles.get(&token).cloned() };
        let Some(info) = info else {
            return Ok(());
        };
        match op {
            "read" | "readAt" => {
                if !info.read {
                    return Err(Self::policy_denied(FsVerb::Read));
                }
                self.check_one_resolved(FsVerb::Read, &info.path, op, true)?;
            }
            "write" => {
                if !info.write {
                    return Err(Self::policy_denied(FsVerb::Write));
                }
                self.check_one_resolved(FsVerb::Write, &info.path, op, true)?;
            }
            "stat" => {
                self.check_one_resolved(FsVerb::Read, &info.path, op, true)?;
            }
            "truncate" => {
                self.check_one_resolved(FsVerb::Write, &info.path, op, true)?;
                self.check_one(FsVerb::Metadata, &info.path, op)?;
            }
            "utimes" => {
                self.check_one_resolved(FsVerb::Metadata, &info.path, op, true)?;
            }
            "seek" | "sync" | "syncData" | "isTerminal" | "setRaw" => {
                if info.read {
                    self.check_one_resolved(FsVerb::Read, &info.path, op, true)?;
                }
                if info.write {
                    self.check_one_resolved(FsVerb::Write, &info.path, op, true)?;
                }
                if !info.read && !info.write {
                    self.check_one_resolved(FsVerb::Read, &info.path, op, true)?;
                }
            }
            "lock" | "unlock" => {
                self.check_one_resolved(FsVerb::Metadata, &info.path, op, true)?;
            }
            _ => {
                return Err(Self::policy_denied(FsVerb::Read));
            }
        }
        Ok(())
    }
    pub fn shutdown(&self) {
        let mut state = lock(&self.state);
        state.shutdown = true;
        for flag in state.cancellations.values() {
            flag.store(true, Ordering::Release);
        }
        state.cursors.clear();
        state.walks.clear();
        self.table.close_all();
    }
    fn walk_token(&self) -> Result<u32, FsError> {
        let mut state = lock(&self.state);
        if state.shutdown {
            return Err(FsError::BadResource);
        }
        state.next_walk = state.next_walk.checked_add(1).ok_or_else(too_large)?;
        Ok(state.next_walk)
    }
    pub fn register_cancel(&self, id: u32, flag: Arc<AtomicBool>) {
        let mut state = lock(&self.state);
        if state.shutdown {
            flag.store(true, Ordering::Release);
        }
        state.cancellations.insert(id, flag);
    }
    pub fn unregister_cancel(&self, id: u32) {
        lock(&self.state).cancellations.remove(&id);
    }
    pub fn cancel(&self, id: u32) {
        if let Some(flag) = lock(&self.state).cancellations.get(&id) {
            flag.store(true, Ordering::Release);
        }
    }
    pub fn budget(
        self: &Arc<Self>,
        bytes: usize,
        queued: bool,
        buffered: bool,
        allow_unbounded: bool,
    ) -> Result<Permit, FsError> {
        let mut state = lock(&self.state);
        if state.shutdown {
            return Err(FsError::BadResource);
        }
        if (queued && state.dispatches >= 256)
            || (buffered && (state.exclusive || bytes > STAGING_LIMIT.saturating_sub(state.staged)))
        {
            return Err(too_large());
        }
        // Admission never takes the exclusive lane. A full upfront reservation
        // still occupies `staged`. Whole-file reads reserve 0 and become
        // exclusive only in `Permit::grow`, after the sole in-flight unbounded
        // read has actually passed the cap.
        let exclusive = false;
        state.dispatches += usize::from(queued);
        state.buffer_jobs += usize::from(buffered);
        state.staged += bytes;
        state.exclusive = state.exclusive || exclusive;
        Ok(Permit {
            backend: Arc::clone(self),
            bytes,
            queued,
            buffered,
            exclusive,
            allow_unbounded,
        })
    }
    fn token(&self) -> Result<u32, FsError> {
        let mut state = lock(&self.state);
        if state.shutdown {
            return Err(FsError::BadResource);
        }
        state.next_token = state.next_token.checked_add(1).ok_or_else(too_large)?;
        Ok(state.next_token)
    }
    pub fn id(&self, token: u32) -> Result<FileHandleId, FsError> {
        lock(&self.state)
            .ids
            .get(&token)
            .copied()
            .ok_or(FsError::BadResource)
    }
    pub fn forget(&self, token: u32) {
        let mut state = lock(&self.state);
        state.ids.remove(&token);
        state.handles.remove(&token);
    }
    pub fn acquire(&self, token: u32) -> Result<FileLease, FsError> {
        self.table.acquire(self.id(token)?)
    }
    pub fn resource_sync(&self, token: u32, op: &str, request: Request) -> Result<Output, FsError> {
        if op == "close" {
            self.table.close(self.id(token)?)?;
            self.forget(token);
            return Ok(Output::Unit);
        }
        // Retained handles are rechecked against the live engine on every
        // operation other than close, so a revocation after open denies
        // subsequent reads/writes/stats on the still-open descriptor.
        self.check_handle(token, op)?;
        resource(
            self.acquire(token)?,
            op,
            request,
            &AtomicBool::new(false),
            false,
        )
    }
    pub fn dispatch(
        &self,
        op: &str,
        mut r: Request,
        cancel: &AtomicBool,
        mut permit: Option<&mut Permit>,
    ) -> Result<Output, FsError> {
        if cancel.load(Ordering::Acquire) {
            return Err(FsError::Aborted);
        }
        if lock(&self.state).shutdown {
            return Err(FsError::BadResource);
        }
        // The table itself reserves open/create and cursors. Other path I/O
        // reserves before touching disk, including atomic/stream temporaries.
        let _reservation = if matches!(
            op,
            "readFile"
                | "readTextFile"
                | "writeFile"
                | "writeTextFile"
                | "writeFileAtomic"
                | "mktemp"
                | "mkdtemp"
                | "cp"
                | "copyFile"
                | "move"
        ) {
            Some(self.table.reserve()?)
        } else {
            None
        };
        // Runtime permission gate: a denial returns before any file or
        // directory is opened, read, stated, listed, created, truncated,
        // renamed, or removed.
        self.check_op(op, &mut r)?;
        let path = &r.path;
        let to = &r.to;
        match op {
            "cwd" => return Ok(Output::Json(cwd()?.into())),
            "uid" => return Ok(Output::Json(json!(uid()))),
            "gid" => return Ok(Output::Json(json!(gid()))),
            "umask" => return Ok(Output::Json(self.context.umask(r.mask)?.into())),
            "readFile" | "readTextFile" => {
                let allow_fifo = r.allow_fifo;
                let read_options = ReadOptions {
                    max_bytes: r.max_bytes(),
                };
                // Checked mode reads through the handle-relative
                // no-follow opener; the fast path keeps the direct read.
                let bytes = if self.is_fast_path() {
                    read_file_cancellable_with_budget(
                        path,
                        read_options,
                        Some(cancel),
                        allow_fifo,
                        |n| match permit.as_mut() {
                            Some(p) => p.grow(n),
                            None => Ok(()),
                        },
                    )?
                } else {
                    read_file_checked_nofollow_cancellable(
                        path,
                        read_options,
                        Some(cancel),
                        allow_fifo,
                        |n| match permit.as_mut() {
                            Some(p) => p.grow(n),
                            None => Ok(()),
                        },
                    )?
                };
                return Ok(Output::Bytes(bytes));
            }
            "writeFile" | "writeTextFile" => {
                let write_options = WriteFileOptions {
                    create: r.boolean("create", true),
                    create_new: r.boolean("createNew", false),
                    append: r.boolean("append", false),
                    mode: r.mode(),
                    max_bytes: r.max_bytes(),
                };
                if self.is_fast_path() {
                    write_file_cancellable(path, &r.data, write_options, Some(cancel))?;
                } else {
                    write_file_checked_nofollow_cancellable(
                        path,
                        &r.data,
                        write_options,
                        Some(cancel),
                    )?;
                }
            }
            "writeFileAtomic" => {
                let atomic_options = AtomicFileOptions {
                    sync: r.boolean("sync", true),
                    overwrite: r.boolean("overwrite", true),
                    mode: r.mode(),
                };
                if self.is_fast_path() {
                    write_file_atomic_cancellable(path, &r.data, atomic_options, Some(cancel))?;
                } else {
                    write_file_atomic_checked_nofollow(Path::new(path), &r.data, atomic_options)?;
                }
            }
            "stat" => {
                return metadata(if self.is_fast_path() {
                    stat_rich(path)?
                } else {
                    stat_checked_nofollow_rich(Path::new(path), true)?
                });
            }
            "lstat" => {
                return metadata(if self.is_fast_path() {
                    lstat_rich(path)?
                } else {
                    stat_checked_nofollow_rich(Path::new(path), false)?
                });
            }
            "isDir" => {
                return Ok(Output::Json(
                    if self.is_fast_path() {
                        isdir(path)?
                    } else {
                        stat_checked_nofollow(Path::new(path), false)?.is_directory
                    }
                    .into(),
                ));
            }
            "isFile" => {
                return Ok(Output::Json(
                    if self.is_fast_path() {
                        isfile(path)?
                    } else {
                        stat_checked_nofollow(Path::new(path), false)?.is_file
                    }
                    .into(),
                ));
            }
            "realpath" => return path_output(realpath(path)?),
            "readlink" => {
                return Ok(Output::Json(
                    if self.is_fast_path() {
                        readlink(path)?
                    } else {
                        readlink_checked_nofollow(Path::new(path))?
                            .to_string_lossy()
                            .into_owned()
                    }
                    .into(),
                ));
            }
            "open" | "create" => {
                let token = self.token()?;
                let id = if self.is_fast_path() {
                    self.table.open(path, r.open_options())?
                } else {
                    self.table.open_checked_nofollow(path, r.open_options())?
                };
                if r.stream_write
                    && let Some(mode) = r.mode()
                    && let Err(error) = self.table.set_mode(id, mode)
                {
                    let _ = self.table.close(id);
                    return Err(error);
                }
                let mut state = lock(&self.state);
                if state.shutdown {
                    self.table.finalize(id)?;
                    return Err(FsError::BadResource);
                }
                state.ids.insert(token, id);
                let open_options = r.open_options();
                state.handles.insert(
                    token,
                    HandlePerm {
                        path: r.path.clone(),
                        read: open_options.read,
                        write: open_options.write || open_options.append,
                    },
                );
                return Ok(Output::Json(token.into()));
            }
            "chmod" => {
                if self.is_fast_path() {
                    chmod(path, r.mode)?;
                } else {
                    chmod_checked_nofollow(Path::new(path), r.mode, true)?;
                }
            }
            "chown" => {
                if self.is_fast_path() {
                    chown(path, r.uid, r.gid)?;
                } else {
                    chown_checked_nofollow(Path::new(path), r.uid, r.gid, true)?;
                }
            }
            "utimes" => {
                if self.is_fast_path() {
                    utime(path, r.atime, r.mtime)?;
                } else {
                    utimes_checked_nofollow(Path::new(path), r.atime, r.mtime, true)?;
                }
            }
            "truncate" => {
                if self.is_fast_path() {
                    truncate(path, r.len)?;
                } else {
                    truncate_checked_nofollow(Path::new(path), r.len)?;
                }
            }
            "mkdir" => {
                if self.is_fast_path() {
                    mkdir_with_mode(path, r.boolean("recursive", false), r.mode())?;
                } else {
                    mkdir_checked_nofollow(
                        Path::new(path),
                        r.boolean("recursive", false),
                        r.mode(),
                    )?;
                }
            }
            "rm" => {
                let remove_options = RemoveOptions {
                    recursive: r.boolean("recursive", false),
                };
                if self.is_fast_path() {
                    rm(path, remove_options)?;
                } else {
                    let mut authorize = self.checked_authorize(op);
                    remove_checked_nofollow_authorized(
                        Path::new(path),
                        remove_options,
                        &mut authorize,
                    )?;
                }
            }
            "rename" => {
                if self.is_fast_path() {
                    rename(path, to)?;
                } else {
                    rename_checked_nofollow(Path::new(path), Path::new(to))?;
                }
            }
            "link" => {
                if self.is_fast_path() {
                    link(path, to)?;
                } else {
                    link_checked_nofollow(Path::new(path), Path::new(to))?;
                }
            }
            "symlink" => {
                let kind = match r.options["type"].as_str() {
                    Some("file") => Some(SymlinkKind::File),
                    Some("dir") => Some(SymlinkKind::Dir),
                    Some("junction") => Some(SymlinkKind::Junction),
                    _ => None,
                };
                if self.is_fast_path() {
                    symlink_with_options(path, to, kind)?;
                } else {
                    symlink_checked_nofollow(Path::new(path), Path::new(to), kind)?;
                }
            }
            "ensureDir" => {
                if self.is_fast_path() {
                    ensure_dir(path)?;
                } else {
                    ensure_dir_checked_nofollow(Path::new(path))?;
                }
            }
            "ensureFile" => {
                if self.is_fast_path() {
                    ensure_file(path)?;
                } else {
                    ensure_file_checked_nofollow(Path::new(path))?;
                }
            }
            "ensureLink" => {
                if self.is_fast_path() {
                    ensure_link(path, to)?;
                } else {
                    ensure_link_checked_nofollow(Path::new(path), Path::new(to))?;
                }
            }
            "ensureSymlink" => {
                if self.is_fast_path() {
                    ensure_symlink(path, to)?;
                } else {
                    ensure_symlink_checked_nofollow(Path::new(path), Path::new(to))?;
                }
            }
            "emptyDir" => {
                if self.is_fast_path() {
                    empty_dir(path)?;
                } else {
                    let mut authorize = self.checked_authorize(op);
                    empty_dir_checked_nofollow_authorized(Path::new(path), &mut authorize)?;
                }
            }
            "mktemp" | "mkdtemp" => {
                if self.is_fast_path() {
                    let opts = r.temp_options();
                    return path_output(if op == "mktemp" {
                        mktemp(opts)?
                    } else {
                        mkdtemp(opts)?
                    });
                }
                let mut opts = r.temp_options();
                if opts.dir.is_none() && !path.is_empty() {
                    opts.dir = Some(PathBuf::from(path));
                }
                return path_output(if op == "mktemp" {
                    mktemp_checked_nofollow(opts)?
                } else {
                    mkdtemp_checked_nofollow(opts)?
                });
            }
            "copyFile" => {
                let copy_options = CopyOptions {
                    overwrite: r.boolean("overwrite", false),
                };
                if self.is_fast_path() {
                    copy_file_with_options(path, to, copy_options)?;
                } else {
                    copy_file_checked_nofollow(Path::new(path), Path::new(to), copy_options)?;
                }
            }
            "cp" => {
                let tree_options = CopyTreeOptions {
                    overwrite: r.boolean("overwrite", false),
                    preserve_timestamps: r.boolean("preserveTimestamps", false),
                };
                if self.is_fast_path() {
                    copy_entry(path, to, tree_options)?;
                } else {
                    let mut authorize = self.checked_authorize(op);
                    copy_entry_checked_nofollow_authorized(
                        Path::new(path),
                        Path::new(to),
                        tree_options,
                        &mut authorize,
                    )?;
                }
            }
            "move" => {
                let move_options = MoveOptions {
                    overwrite: r.boolean("overwrite", false),
                };
                if self.is_fast_path() {
                    move_entry(path, to, move_options)?;
                } else {
                    let mut authorize = self.checked_authorize(op);
                    move_checked_nofollow_authorized(
                        Path::new(path),
                        Path::new(to),
                        move_options,
                        &mut authorize,
                    )?;
                }
            }
            "directoryOpen" => {
                let reservation = self.table.reserve()?;
                let token = self.token()?;
                // Reuse native namespace validation before the std streaming
                // seam; unlike readdir_sorted the fast path never
                // materializes a whole directory on the worker. Checked
                // mode instead enumerates once from the pinned no-follow
                // descriptor (bounded by the shared readdir cap).
                if self.is_fast_path() {
                    stat_rich(path)?;
                } else {
                    stat_checked_nofollow(Path::new(path), false)?;
                }
                let granted_read = self.is_fast_path()
                    || self
                        .check_one(vaeljs_module_policy::permissions::FsVerb::Read, path, op)
                        .is_ok();
                let entries = if self.is_fast_path() {
                    EntrySource::Streaming(std::fs::read_dir(path).map_err(native_io)?)
                } else {
                    EntrySource::Pinned(read_dir_checked_nofollow(Path::new(path))?.into_iter())
                };
                let cursor = Cursor {
                    entries,
                    remaining: r.limit,
                    path: r.path.clone(),
                    granted_read,
                    _reservation: reservation,
                };
                let mut state = lock(&self.state);
                if state.shutdown {
                    return Err(FsError::BadResource);
                }
                state.cursors.insert(token, cursor);
                return Ok(Output::Json(token.into()));
            }
            "directoryRead" => {
                let mut cursor = lock(&self.state)
                    .cursors
                    .remove(&r.cursor)
                    .ok_or(FsError::BadResource)?;
                // Recheck the authorized directory path on every batch so
                // a revocation after open denies subsequent reads.
                if !self.is_fast_path() {
                    let recheck = self
                        .check_one_resolved(
                            vaeljs_module_policy::permissions::FsVerb::List,
                            &cursor.path.clone(),
                            op,
                            true,
                        )
                        .and_then(|_| {
                            if cursor.granted_read {
                                self.check_one(
                                    vaeljs_module_policy::permissions::FsVerb::Read,
                                    &cursor.path.clone(),
                                    op,
                                )?;
                            }
                            Ok(())
                        });
                    if let Err(error) = recheck {
                        lock(&self.state).cursors.insert(r.cursor, cursor);
                        return Err(error);
                    }
                }
                let result = directory_batch(&mut cursor, r.limit, self);
                let mut state = lock(&self.state);
                if !state.shutdown {
                    state.cursors.insert(r.cursor, cursor);
                }
                return result;
            }
            "directoryClose" => {
                lock(&self.state).cursors.remove(&r.cursor);
            }
            "walkOpen" => {
                validate_native_walk_path(path)?;
                let reservation = self.table.reserve()?;
                let max_depth = r.options["maxDepth"]
                    .as_u64()
                    .map_or(64usize, |v| usize::try_from(v).unwrap_or(usize::MAX))
                    .min(64);
                let options = NativeWalkOptions {
                    max_depth,
                    max_entries: 65_536,
                    follow_symlinks: self.is_fast_path() && r.boolean("followSymlinks", false),
                    canonicalize: r.boolean("canonicalize", true),
                    include_files: r.boolean("includeFiles", true),
                    include_dirs: r.boolean("includeDirs", true),
                    include_symlinks: r.boolean("includeSymlinks", true),
                };
                let granted_read = self.is_fast_path()
                    || self
                        .check_one(vaeljs_module_policy::permissions::FsVerb::Read, path, op)
                        .is_ok();
                // Checked mode never hands a pathname to the lazy
                // path-based walk: entries are materialized eagerly
                // from the retained pinned root descriptor stack and
                // rechecked per entry at disclosure time.
                let source = if self.is_fast_path() {
                    WalkSource::Native(Box::new(NativeWalk::new(path, options)?))
                } else {
                    WalkSource::Pinned {
                        entries: walk_checked_nofollow(Path::new(path), &options)?.into(),
                        last_dir: None,
                    }
                };
                let token = self.walk_token()?;
                lock(&self.state).walks.insert(
                    token,
                    WalkCursor {
                        source,
                        pending_error: None,
                        path: r.path.clone(),
                        granted_read,
                        _reservation: reservation,
                    },
                );
                return Ok(Output::Json(token.into()));
            }
            "walkSkip" => {
                let mut cursor = lock(&self.state)
                    .walks
                    .remove(&r.cursor)
                    .ok_or(FsError::BadResource)?;
                if !self.is_fast_path() {
                    let recheck = self
                        .check_one_resolved(
                            vaeljs_module_policy::permissions::FsVerb::List,
                            &cursor.path.clone(),
                            op,
                            true,
                        )
                        .and_then(|_| {
                            if cursor.granted_read {
                                self.check_one(
                                    vaeljs_module_policy::permissions::FsVerb::Read,
                                    &cursor.path.clone(),
                                    op,
                                )?;
                            }
                            Ok(())
                        });
                    if let Err(error) = recheck {
                        lock(&self.state).walks.insert(r.cursor, cursor);
                        return Err(error);
                    }
                }
                match &mut cursor.source {
                    WalkSource::Native(walk) => walk.skip_descendants(),
                    WalkSource::Pinned { entries, last_dir } => {
                        if let Some(dir) = last_dir.take() {
                            while entries
                                .front()
                                .is_some_and(|entry| is_descendant_path(&entry.path, &dir))
                            {
                                entries.pop_front();
                            }
                        }
                    }
                }
                lock(&self.state).walks.insert(r.cursor, cursor);
            }
            "walkRead" => {
                let mut cursor = lock(&self.state)
                    .walks
                    .remove(&r.cursor)
                    .ok_or(FsError::BadResource)?;
                if !self.is_fast_path() {
                    let recheck = self
                        .check_one_resolved(
                            vaeljs_module_policy::permissions::FsVerb::List,
                            &cursor.path.clone(),
                            op,
                            true,
                        )
                        .and_then(|_| {
                            if cursor.granted_read {
                                self.check_one(
                                    vaeljs_module_policy::permissions::FsVerb::Read,
                                    &cursor.path.clone(),
                                    op,
                                )?;
                            }
                            Ok(())
                        });
                    if let Err(error) = recheck {
                        lock(&self.state).walks.insert(r.cursor, cursor);
                        return Err(error);
                    }
                }
                if let Some(error) = cursor.pending_error.take() {
                    return Err(error);
                }
                let mut out = Vec::new();
                match &mut cursor.source {
                    WalkSource::Native(walk) => {
                        let batch = walk.next_batch(r.limit.min(256));
                        for item in batch {
                            match item {
                                Ok(entry) => {
                                    // Filter denied descendants so they are never
                                    // disclosed inside an allowed parent tree.
                                    if !self.entry_visible(&entry.path, entry.is_directory, op) {
                                        continue;
                                    }
                                    out.push(json!({
                                        "path": entry.path, "name": entry.name,
                                        "isFile": entry.is_file, "isDirectory": entry.is_directory,
                                        "isSymlink": entry.is_symlink,
                                    }));
                                }
                                Err(error) => {
                                    if out.is_empty() {
                                        lock(&self.state).walks.insert(r.cursor, cursor);
                                        return Err(error.cause);
                                    }
                                    cursor.pending_error = Some(error.cause);
                                    break;
                                }
                            }
                        }
                    }
                    WalkSource::Pinned { entries, last_dir } => {
                        let limit = r.limit.min(256);
                        while out.len() < limit {
                            let Some(entry) = entries.pop_front() else {
                                break;
                            };
                            if !self.entry_visible(&entry.path, entry.is_directory, op) {
                                continue;
                            }
                            let is_directory = entry.is_directory;
                            if is_directory {
                                *last_dir = Some(entry.path.clone());
                            }
                            out.push(json!({
                                "path": entry.path, "name": entry.name,
                                "isFile": entry.is_file, "isDirectory": entry.is_directory,
                                "isSymlink": entry.is_symlink,
                            }));
                            if is_directory {
                                break;
                            }
                        }
                    }
                }
                lock(&self.state).walks.insert(r.cursor, cursor);
                return Ok(Output::Json(out.into()));
            }
            "walkClose" => {
                lock(&self.state).walks.remove(&r.cursor);
            }
            _ => {
                return Err(FsError::InvalidArgument {
                    reason: "unknown operation",
                });
            }
        }
        Ok(Output::Unit)
    }
}

pub(super) struct Permit {
    backend: Arc<Backend>,
    bytes: usize,
    queued: bool,
    buffered: bool,
    exclusive: bool,
    /// `maxBytes` was omitted. Only this kind of read may pass the cap.
    allow_unbounded: bool,
}
impl Permit {
    fn grow(&mut self, bytes: usize) -> Result<(), FsError> {
        if bytes == 0 {
            return Ok(());
        }
        let mut state = lock(&self.backend.state);
        if state.shutdown {
            return Err(FsError::BadResource);
        }
        let total = state.staged.checked_add(bytes).ok_or_else(too_large)?;
        let next = self.bytes.saturating_add(bytes);
        // Only the sole in-flight unbounded read may grow past the cap, and
        // only once it has actually done so does the lane become exclusive.
        // A bounded read is refused at the cap even when it is alone.
        if next > STAGING_LIMIT || total > STAGING_LIMIT {
            let sole_unbounded = self.allow_unbounded && self.buffered && state.buffer_jobs == 1;
            if !sole_unbounded {
                return Err(too_large());
            }
            state.exclusive = true;
            self.exclusive = true;
        }
        state.staged = total;
        self.bytes = next;
        Ok(())
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = lock(&self.backend.state);
        state.dispatches -= usize::from(self.queued);
        state.buffer_jobs -= usize::from(self.buffered);
        state.staged -= self.bytes;
        if self.exclusive {
            state.exclusive = false;
        }
    }
}

fn validate_native_walk_path(path: &str) -> Result<(), FsError> {
    if path.is_empty() {
        return Err(FsError::InvalidPath {
            reason: "path must not be empty",
            source: None,
        });
    }
    if path.contains('\0') {
        return Err(FsError::InvalidPath {
            reason: "path must not contain a NUL byte",
            source: None,
        });
    }
    Ok(())
}

fn path_output(path: PathBuf) -> Result<Output, FsError> {
    Ok(Output::Json(
        path.into_os_string()
            .into_string()
            .map_err(|_| FsError::InvalidUtf8 {
                reason: "invalid output path encoding",
            })?
            .into(),
    ))
}

fn directory_batch(
    cursor: &mut Cursor,
    limit: usize,
    backend: &Backend,
) -> Result<Output, FsError> {
    let count = limit.min(256).min(cursor.remaining);
    let mut result = Vec::with_capacity(count);
    let mut consumed = 0usize;
    while result.len() < count {
        let Some(entry) = cursor.entries.next_entry() else {
            break;
        };
        consumed += 1;
        let entry = entry?;
        let name = entry.name;
        // Denied children inside an allowed parent are filtered out, never
        // disclosed (checked mode only; fast path is a no-op check).
        let child = Path::new(&cursor.path).join(&name);
        if !backend.entry_visible(
            &child.to_string_lossy(),
            entry.is_directory,
            "directoryRead",
        ) {
            continue;
        }
        result.push(json!({
            "name": name, "isFile": entry.is_file, "isDirectory": entry.is_directory,
            "isSymlink": entry.is_symlink,
        }));
    }
    cursor.remaining = cursor.remaining.saturating_sub(consumed);
    if cursor.remaining == 0 || limit == 0 {
        // Overflow probe: error only when a *visible* entry remains.
        while let Some(entry) = cursor.entries.next_entry() {
            let entry = entry?;
            let child = Path::new(&cursor.path).join(&entry.name);
            if backend.entry_visible(
                &child.to_string_lossy(),
                entry.is_directory,
                "directoryRead",
            ) {
                return Err(too_large());
            }
            cursor.remaining = cursor.remaining.saturating_sub(1);
        }
    }
    Ok(Output::Json(result.into()))
}

fn nullable(value: Option<u64>) -> Value {
    json!(value.filter(|value| *value <= SAFE_INTEGER))
}
fn metadata(info: FsFileInfo) -> Result<Output, FsError> {
    if info.size > SAFE_INTEGER || info.dev > SAFE_INTEGER {
        return Err(too_large());
    }
    let identity = info.ino.map(|ino| format!("{}:{ino}", info.dev));
    Ok(Output::Json(json!({
        "isFile": info.is_file, "isDirectory": info.is_directory, "isSymlink": info.is_symlink,
        "size": info.size, "dev": info.dev, "ino": nullable(info.ino), "mode": info.mode,
        "nlink": nullable(info.nlink), "uid": info.uid, "gid": info.gid, "rdev": nullable(info.rdev),
        "blksize": nullable(info.blksize), "blocks": nullable(info.blocks),
        "isBlockDevice": info.is_block_device, "isCharDevice": info.is_char_device,
        "isFifo": info.is_fifo, "isSocket": info.is_socket, "readonly": info.readonly,
        "modifiedMs": info.modified_ms, "accessedMs": info.atime_ms, "createdMs": info.birthtime_ms,
        "identity": identity,
    })))
}

pub(super) fn resource(
    mut lease: FileLease,
    op: &str,
    request: Request,
    cancel: &AtomicBool,
    asynchronous: bool,
) -> Result<Output, FsError> {
    if cancel.load(Ordering::Acquire) {
        return Err(FsError::Aborted);
    }
    match op {
        "read" => {
            return Ok(match lease.read(request.length)? {
                Some(bytes) => Output::Bytes(bytes),
                None => Output::Json(Value::Null),
            });
        }
        "seek" => {
            let position = request.position()?;
            return Ok(Output::Json(lease.seek(position)?.into()));
        }
        "readAt" => {
            let position = request.position()?;
            return Ok(match lease.read_at(request.length, position)? {
                Some(bytes) => Output::Bytes(bytes),
                None => Output::Json(Value::Null),
            });
        }
        "write" => return Ok(Output::Json(lease.write(&request.data)?.into())),
        "stat" => return metadata(lease.stat()?),
        "sync" => lease.sync()?,
        "syncData" => lease.sync_data()?,
        "truncate" => lease.truncate(request.len)?,
        "utimes" => lease.utime(request.atime, request.mtime)?,
        "lock" if asynchronous => {
            lease.lock_cancellable(request.exclusive.unwrap_or(true), cancel)?
        }
        "lock" => lease.lock(request.exclusive.unwrap_or(true))?,
        "unlock" => lease.unlock()?,
        "isTerminal" => return Ok(Output::Json(lease.is_terminal()?.into())),
        "setRaw" => lease.set_raw()?,
        _ => return Err(FsError::BadResource),
    }
    Ok(Output::Unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Critical admission boundary; public fast-I/O pressure cannot force native
    // completions to remain pending on every scheduler.
    #[test]
    fn fs_dispatch_admission_caps_held_jobs_and_releases_on_drop() {
        let backend = Arc::new(Backend::new());
        let permits: Vec<_> = (0..256)
            .map(|_| backend.budget(0, true, false, false).unwrap())
            .collect();
        assert!(matches!(
            backend.budget(0, true, false, false),
            Err(FsError::TooLarge { .. })
        ));
        assert!(
            backend.budget(0, false, false, false).is_ok(),
            "sync cleanup can run"
        );
        drop(permits);
        let permit = backend.budget(STAGING_LIMIT, true, true, false).unwrap();
        assert!(matches!(
            backend.budget(1, false, true, false),
            Err(FsError::TooLarge { .. })
        ));
        drop(permit);
        assert!(backend.budget(1, false, true, false).is_ok());
        backend.shutdown();
        assert!(matches!(
            backend.budget(0, false, false, false),
            Err(FsError::BadResource)
        ));
    }

    #[test]
    fn present_max_bytes_is_never_an_unbounded_read() {
        let float_limit = deno_core::serde_json::Number::from_f64(4_294_967_296.0).unwrap();
        assert!(
            float_limit.as_u64().is_none(),
            "serde_json stores this safe integer as f64"
        );
        let present = Request {
            options: json!({ "maxBytes": float_limit }),
            ..Request::default()
        };
        assert_eq!(present.max_bytes(), Some(4_294_967_296));
        assert!(!present.allow_unbounded("readFile"));
        let garbage = Request {
            options: json!({ "maxBytes": "nope" }),
            ..Request::default()
        };
        assert!(garbage.max_bytes().is_none());
        assert!(
            !garbage.allow_unbounded("readTextFile"),
            "a present non-integer must not enter the exclusive path"
        );
        assert!(Request::default().allow_unbounded("readFile"));
        assert!(!Request::default().allow_unbounded("writeFile"));
    }

    #[test]
    fn unbounded_read_is_exclusive_only_after_it_grows_past_the_cap() {
        let backend = Arc::new(Backend::new());
        let mut sole = backend.budget(0, true, true, true).unwrap();
        let other = backend.budget(0, false, true, false).unwrap();
        drop(other);
        sole.grow(STAGING_LIMIT).unwrap();
        assert!(
            backend.budget(0, false, true, false).is_ok(),
            "a full cap without exclusive still admits a zero reservation"
        );
        sole.grow(1).unwrap();
        assert!(matches!(
            backend.budget(0, false, true, false),
            Err(FsError::TooLarge { .. })
        ));
        drop(sole);
        let mut bounded = backend.budget(0, false, true, false).unwrap();
        bounded.grow(STAGING_LIMIT).unwrap();
        assert!(
            matches!(bounded.grow(1), Err(FsError::TooLarge { .. })),
            "a bounded read must not pass the cap even when it is alone"
        );
        drop(bounded);
        let mut first = backend.budget(0, true, true, true).unwrap();
        let mut second = backend.budget(0, true, true, true).unwrap();
        assert!(matches!(
            first.grow(STAGING_LIMIT + 1),
            Err(FsError::TooLarge { .. })
        ));
        assert!(matches!(
            second.grow(STAGING_LIMIT + 1),
            Err(FsError::TooLarge { .. })
        ));
    }

    // Private binding budget: reaching tiny cursor limits through the public
    // facade would require a 65,537-entry fixture or a depth-65 traversal.
    #[test]
    fn fs_directory_cursor_probes_overflow_and_releases_reservation() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("a"), []).unwrap();
        std::fs::write(directory.path().join("b"), []).unwrap();
        let backend = Backend::new();
        backend.set_permissions(
            Arc::new(vaeljs_module_policy::permissions::PermissionEngine::allow_all()),
            directory.path().to_path_buf(),
        );
        let cancel = AtomicBool::new(false);
        let Output::Json(token) = backend
            .dispatch(
                "directoryOpen",
                Request {
                    path: directory.path().to_str().unwrap().into(),
                    limit: 1,
                    ..Request::default()
                },
                &cancel,
                None,
            )
            .unwrap()
        else {
            panic!("cursor token");
        };
        let token = token.as_u64().unwrap() as u32;
        assert_eq!(backend.table.len(), 1);
        let error = match backend.dispatch(
            "directoryRead",
            Request {
                cursor: token,
                limit: 1,
                ..Request::default()
            },
            &cancel,
            None,
        ) {
            Err(error) => error,
            Ok(_) => panic!("overflow must not return a truncated snapshot"),
        };
        assert_eq!(error.code(), FsErrorCode::TooLarge);
        backend
            .dispatch(
                "directoryClose",
                Request {
                    cursor: token,
                    ..Request::default()
                },
                &cancel,
                None,
            )
            .unwrap();
        assert!(backend.table.is_empty());

        let Output::Json(token) = backend
            .dispatch(
                "directoryOpen",
                Request {
                    path: directory.path().to_str().unwrap().into(),
                    limit: 0,
                    ..Request::default()
                },
                &cancel,
                None,
            )
            .unwrap()
        else {
            panic!("cursor token");
        };
        assert!(matches!(
            backend.dispatch(
                "directoryRead",
                Request {
                    cursor: token.as_u64().unwrap() as u32,
                    limit: 0,
                    ..Request::default()
                },
                &cancel,
                None
            ),
            Err(FsError::TooLarge { .. })
        ));
        backend.shutdown();
        assert!(backend.table.is_empty());
    }

    // Critical numeric conversion cannot be exercised with a portable real
    // inode whose size/device/inode identity exceeds the JS safe-integer range.
    #[test]
    fn fs_metadata_rejects_required_overflow_and_nulls_nullable_overflow() {
        let directory = tempfile::tempdir().unwrap();
        let mut info = stat_rich(directory.path()).unwrap();
        info.size = SAFE_INTEGER + 1;
        assert!(matches!(
            metadata(info.clone()),
            Err(FsError::TooLarge { .. })
        ));
        info.size = 0;
        info.dev = SAFE_INTEGER + 1;
        assert!(matches!(
            metadata(info.clone()),
            Err(FsError::TooLarge { .. })
        ));
        info.dev = 7;
        info.ino = Some(SAFE_INTEGER + 1);
        let Output::Json(value) = metadata(info).unwrap() else {
            panic!("metadata");
        };
        assert!(value["ino"].is_null());
        assert_eq!(value["identity"], format!("7:{}", SAFE_INTEGER + 1));
    }
}
