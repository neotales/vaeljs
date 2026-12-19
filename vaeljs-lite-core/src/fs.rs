//! Native facade adapter. Only owned DTOs and exclusive file leases cross the
//! reactor boundary; JavaScript values never enter worker jobs.
use rquickjs::{
    Array, Class, Ctx, Function, IntoJs, JsLifetime, Object, Result, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::Constructor,
    object::Accessor,
};
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use vaeljs_std::fs::*;

const STAGING_LIMIT: usize = 32 * 1024 * 1024;
const DISPATCH_LIMIT: usize = 256;
/// Connected idle FIFO reads block a shared Lite worker until data, EOF, or
/// cancellation. Two leaves the 4–16 thread pool free for unrelated filesystem
/// work; a further FIFO read fails immediately instead of waiting.
const MAX_CONCURRENT_FIFO_READS: usize = 2;
/// Per-FIFO share of [`STAGING_LIMIT`]. With [`MAX_CONCURRENT_FIFO_READS`] at
/// two, stalled FIFOs hold at most 8 MiB, so 24 MiB stays free for unrelated
/// buffered reads and writes.
const FIFO_STAGING_LIMIT: usize = 4 * 1024 * 1024;
type NativeResult<T> = std::result::Result<T, FsError>;

/// Runtime-owned native state, separate from both Node fd tables and VFS.
pub(super) struct FsState {
    table: Arc<FileResourceTable>,
    process: ProcessFsContext,
    cursors: Mutex<HashMap<usize, DirectoryCursor>>,
    walks: Mutex<HashMap<usize, WalkCursor>>,
    next_cursor: AtomicUsize,
    next_walk: AtomicUsize,
    admission: Mutex<Admission>,
    /// Async FIFO reads currently inside the cancellable wait.
    fifo_reads: AtomicUsize,
    permissions: Mutex<crate::perm_state::PermSnapshot>,
    unrestricted_fast_path: AtomicBool,
}
struct DirectoryCursor {
    entries: VecDeque<DirEntry>,
    /// Anchored authorized directory path, rechecked on every read.
    path: String,
    /// Whether `Read` on the directory was granted at open time; later
    /// reads recheck `Read` only when it was granted at open.
    granted_read: bool,
    _slot: FileReservation,
}
/// Walk entry source: lazy `NativeWalk` on the unrestricted fast
/// path; eager pinned-descriptor materialization in checked mode.
enum WalkSource {
    Native(Box<NativeWalk>),
    Pinned {
        entries: VecDeque<vaeljs_std::fs::WalkEntry>,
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
    /// Whether `Read` on the root was granted at open time (see above).
    granted_read: bool,
    _slot: FileReservation,
}
impl FsState {
    pub(super) fn new(worker: bool) -> Self {
        Self {
            table: Arc::new(FileResourceTable::new()),
            process: ProcessFsContext::new(worker),
            cursors: Mutex::new(HashMap::new()),
            walks: Mutex::new(HashMap::new()),
            next_cursor: AtomicUsize::new(1),
            next_walk: AtomicUsize::new(1),
            admission: Mutex::new(Admission::default()),
            fifo_reads: AtomicUsize::new(0),
            // Fail closed until assembly installs the runtime engine via
            // `set_permissions` (always called before guest code runs).
            permissions: Mutex::new(crate::perm_state::PermSnapshot {
                engine: Arc::new(vaeljs_module_policy::permissions::PermissionEngine::deny_all()),
                cwd: crate::perm_state::startup_cwd_canonical(),
                fast_path: false,
            }),
            unrestricted_fast_path: AtomicBool::new(false),
        }
    }
    /// Installs the runtime permission engine and anchored startup cwd.
    /// Called once at assembly, before guest code runs.
    pub(super) fn set_permissions(
        &self,
        engine: Arc<vaeljs_module_policy::permissions::PermissionEngine>,
        cwd: PathBuf,
    ) {
        let fast_path = engine.is_unrestricted_fast_path();
        *self.permissions.lock().unwrap_or_else(|e| e.into_inner()) =
            crate::perm_state::PermSnapshot {
                engine,
                cwd,
                fast_path,
            };
        self.unrestricted_fast_path
            .store(fast_path, Ordering::Release);
    }
    fn perm_snapshot(&self) -> crate::perm_state::PermSnapshot {
        self.permissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    fn check_fs(
        &self,
        verb: vaeljs_module_policy::permissions::FsVerb,
        path: &str,
        op: &str,
    ) -> NativeResult<()> {
        if self.unrestricted_fast_path.load(Ordering::Acquire) {
            return Ok(());
        }
        let snap = self.perm_snapshot();
        crate::perm_state::check_fs_host_snapshot(&snap, verb, path, "vael:fs", op).map_err(
            |denied| FsError::PolicyDenied {
                verb: denied.verb.name(),
            },
        )
    }
    fn check_fs_resolved(
        &self,
        verb: vaeljs_module_policy::permissions::FsVerb,
        path: &str,
        op: &str,
        follow_leaf_allowed: bool,
    ) -> NativeResult<PathBuf> {
        if self.unrestricted_fast_path.load(Ordering::Acquire) {
            return Ok(PathBuf::from(path));
        }
        let snap = self.perm_snapshot();
        if snap.fast_path {
            return Ok(PathBuf::from(path));
        }
        crate::perm_state::check_fs_host_snapshot_checked(
            &snap,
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
        if self.unrestricted_fast_path.load(Ordering::Acquire) {
            return true;
        }
        if self.check_fs(FsVerb::List, child, op).is_err() {
            return false;
        }
        is_directory || self.check_fs(FsVerb::Read, child, op).is_ok()
    }
    /// Builds the permission predicate threaded into checked pinned
    /// traversals: every entry opened/copied/removed is authorized
    /// through the live engine at that moment.
    fn checked_authorize<'a>(
        &'a self,
        op: &'a str,
    ) -> impl FnMut(&std::path::Path, CheckedFsVerb, bool) -> NativeResult<()> + 'a {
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
            self.check_fs(fs_verb, &path.to_string_lossy(), op)
        }
    }
    /// Directory `renameat` relocates a whole subtree atomically, so
    /// per-descendant authorization during the move itself is
    /// impossible. Fail closed unless the engine query proves the
    /// entire source tree uniformly granted.
    fn ensure_directory_rename_atomic(&self, src: &str) -> NativeResult<()> {
        use vaeljs_module_policy::permissions::{FsVerb, PermissionDomain, PermissionState};
        if self.unrestricted_fast_path.load(Ordering::Acquire) {
            return Ok(());
        }
        let src_path = std::path::Path::new(src);
        let Ok(meta) = std::fs::symlink_metadata(src_path) else {
            return Ok(());
        };
        if !meta.is_dir() {
            return Ok(());
        }
        let snap = self.perm_snapshot();
        if snap.fast_path {
            return Ok(());
        }
        let selector = format!("tree:{}", src_path.to_string_lossy());
        match snap
            .engine
            .query(PermissionDomain::Fs, None, Some(&selector), &snap.cwd)
        {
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
        check_src: &dyn Fn(&Self, &std::path::Path, bool) -> NativeResult<()>,
        check_dest: &dyn Fn(&Self, &std::path::Path, bool) -> NativeResult<()>,
    ) -> NativeResult<()> {
        if self.unrestricted_fast_path.load(Ordering::Acquire) {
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
            // scan itself; mutations re-pin every level.
            let entries = read_dir_checked_nofollow(&dir)?;
            for entry in entries {
                if entry.is_symlink {
                    return Err(Self::policy_denied(
                        vaeljs_module_policy::permissions::FsVerb::Read,
                    ));
                }
                let child = dir.join(&entry.name);
                let is_dir = entry.is_directory;
                check_src(self, &child, is_dir)?;
                if let Some(dest_root) = dest {
                    let rel = child.strip_prefix(&src_path).unwrap_or(&child);
                    let counterpart = std::path::Path::new(dest_root).join(rel);
                    check_dest(self, &counterpart, is_dir)?;
                }
                if is_dir {
                    stack.push(child);
                }
            }
        }
        Ok(())
    }
    /// Rechecks a retained open handle against the live engine on every
    /// operation other than close.
    fn check_handle(&self, path: &str, read: bool, write: bool, op: &str) -> NativeResult<()> {
        use vaeljs_module_policy::permissions::FsVerb;
        if self.unrestricted_fast_path.load(Ordering::Acquire) || op == "close" {
            return Ok(());
        }
        match op {
            "read" | "readAt" => {
                if !read {
                    return Err(Self::policy_denied(FsVerb::Read));
                }
                self.check_fs_resolved(FsVerb::Read, path, op, true)?;
            }
            "write" => {
                if !write {
                    return Err(Self::policy_denied(FsVerb::Write));
                }
                self.check_fs_resolved(FsVerb::Write, path, op, true)?;
            }
            "stat" => {
                self.check_fs_resolved(FsVerb::Read, path, op, true)?;
            }
            "truncate" => {
                self.check_fs_resolved(FsVerb::Write, path, op, true)?;
                self.check_fs(FsVerb::Metadata, path, op)?;
            }
            "utimes" => {
                self.check_fs_resolved(FsVerb::Metadata, path, op, true)?;
            }
            "seek" | "sync" | "syncData" | "isTerminal" | "setRaw" => {
                if read {
                    self.check_fs_resolved(FsVerb::Read, path, op, true)?;
                }
                if write {
                    self.check_fs_resolved(FsVerb::Write, path, op, true)?;
                }
                if !read && !write {
                    self.check_fs_resolved(FsVerb::Read, path, op, true)?;
                }
            }
            "lock" | "unlock" => {
                self.check_fs_resolved(FsVerb::Metadata, path, op, true)?;
            }
            _ => {
                return Err(Self::policy_denied(FsVerb::Read));
            }
        }
        Ok(())
    }
    /// Permission gate evaluated before any filesystem I/O for `op`.
    /// In checked mode it also rewrites `r.path`/`r.to` to the anchored
    /// resolved absolute paths so subsequent OS I/O never uses the raw
    /// guest string or the live OS cwd.
    fn check_op(&self, op: &str, r: &mut Request) -> NativeResult<()> {
        use vaeljs_module_policy::permissions::FsVerb;
        macro_rules! resolve_field {
            ($field:expr, $verb:expr, $follow:expr) => {{
                let resolved = self.check_fs_resolved($verb, &$field, op, $follow)?;
                $field = resolved.to_string_lossy().into_owned();
            }};
        }
        match op {
            "cwd" | "uid" | "gid" | "umask" | "directoryRead" | "directoryClose" | "walkRead"
            | "walkSkip" | "walkClose" => Ok(()),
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
                let dir_text = match r.options.dir.as_deref() {
                    Some(dir) => dir.to_string_lossy().into_owned(),
                    None => r.path.clone(),
                };
                let resolved = self.check_fs_resolved(FsVerb::Write, &dir_text, op, false)?;
                if r.options.dir.is_some() {
                    r.options.dir = Some(resolved);
                } else {
                    r.path = resolved.to_string_lossy().into_owned();
                }
                Ok(())
            }
            "open" | "create" => {
                if r.options.read {
                    resolve_field!(r.path, FsVerb::Read, false);
                }
                if r.options.write || r.options.append || r.options.truncate || r.options.create {
                    resolve_field!(r.path, FsVerb::Write, false);
                }
                if !r.options.read
                    && !(r.options.write
                        || r.options.append
                        || r.options.truncate
                        || r.options.create)
                {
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
                self.check_fs(FsVerb::Metadata, &r.path, op)
            }
            "rm" | "emptyDir" => {
                resolve_field!(r.path, FsVerb::Remove, true);
                if r.options.recursive || op == "emptyDir" {
                    let root = r.path.clone();
                    self.prewalk_tree(
                        &root,
                        None,
                        op,
                        &|backend, child, _is_dir| {
                            backend.check_fs(FsVerb::Remove, &child.to_string_lossy(), op)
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
                self.check_fs(FsVerb::Remove, &src, op)?;
                self.check_fs(FsVerb::Remove, &dest, op)?;
                // Both `move` and `rename` of a directory pre-authorize
                // every descendant before any mutation.
                self.prewalk_tree(
                    &src,
                    Some(&dest),
                    op,
                    &|backend, child, _is_dir| {
                        backend.check_fs(FsVerb::Read, &child.to_string_lossy(), op)?;
                        backend.check_fs(FsVerb::Remove, &child.to_string_lossy(), op)
                    },
                    &|backend, child, _is_dir| {
                        backend.check_fs(FsVerb::Write, &child.to_string_lossy(), op)
                    },
                )?;
                self.ensure_directory_rename_atomic(&src)?;
                Ok(())
            }
            "copyFile" => {
                resolve_field!(r.path, FsVerb::Read, false);
                resolve_field!(r.to, FsVerb::Write, false);
                if r.options.overwrite {
                    self.check_fs(FsVerb::Remove, &r.to, op)?;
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
                            backend.check_fs(FsVerb::List, &child.to_string_lossy(), op)?;
                        }
                        backend.check_fs(FsVerb::Read, &child.to_string_lossy(), op)
                    },
                    &|backend, child, _is_dir| {
                        backend.check_fs(FsVerb::Write, &child.to_string_lossy(), op)
                    },
                )
            }
            "link" | "ensureLink" => {
                resolve_field!(r.path, FsVerb::Read, false);
                self.check_fs(FsVerb::Link, &r.path, op)?;
                resolve_field!(r.to, FsVerb::Link, false);
                Ok(())
            }
            "symlink" | "ensureSymlink" => {
                resolve_field!(r.to, FsVerb::Link, false);
                if self.unrestricted_fast_path.load(Ordering::Acquire) {
                    return Ok(());
                }
                let target = r.path.clone();
                let parent = PathBuf::from(&r.to)
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("/"));
                let target_abs = if std::path::Path::new(&target).is_absolute() {
                    target.clone()
                } else {
                    parent.join(&target).to_string_lossy().into_owned()
                };
                let resolved_target = crate::perm_state::resolve_checked_host_path(
                    &parent,
                    &target_abs,
                    FsVerb::Read,
                    false,
                    op,
                )
                .map_err(|denied| FsError::PolicyDenied {
                    verb: denied.verb.name(),
                })?;
                let target_str = resolved_target.to_string_lossy().into_owned();
                self.check_fs(FsVerb::Read, &target_str, op)?;
                self.check_fs(FsVerb::Link, &target_str, op)?;
                Ok(())
            }
            _ => {
                if self.unrestricted_fast_path.load(Ordering::Acquire) {
                    Ok(())
                } else {
                    Err(FsError::unsupported("filesystem operation"))
                }
            }
        }
    }
    pub(super) fn close_all(&self) {
        self.table.close_all();
        self.cursors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.walks.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}
impl Drop for FsState {
    fn drop(&mut self) {
        self.close_all();
    }
}

struct FileToken {
    table: Arc<FileResourceTable>,
    id: FileHandleId,
    /// Authorized path/mode captured at open for retained-handle rechecks.
    path: String,
    read: bool,
    write: bool,
}
impl Drop for FileToken {
    fn drop(&mut self) {
        let _ = self.table.finalize(self.id);
    }
}
impl<'js> Trace<'js> for FileToken {
    fn trace<'a>(&self, _: Tracer<'a, 'js>) {}
}
unsafe impl<'js> JsLifetime<'js> for FileToken {
    type Changed<'to> = FileToken;
}
impl<'js> JsClass<'js> for FileToken {
    const NAME: &'static str = "FsResource";
    type Mutable = Readable;
    fn prototype(_: &Ctx<'js>) -> Result<Option<Object<'js>>> {
        // Opaque authority must never inherit a guest-installed `then` getter
        // when an asynchronous open resolves its private token.
        Ok(None)
    }
    fn constructor(_: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

#[derive(Default)]
struct Admission {
    dispatches: usize,
    buffer_jobs: usize,
    staged: usize,
    exclusive: bool,
}
struct Budget {
    state: Arc<FsState>,
    bytes: usize,
    buffered: bool,
    exclusive: bool,
    /// `maxBytes` was omitted on a whole-file read. Only this kind of read may
    /// pass the staging cap, and only once it is the sole buffered job.
    allow_unbounded: bool,
    charged: bool,
}
impl Budget {
    fn reserve(state: &Arc<FsState>, bytes: usize, whole_read: bool) -> NativeResult<Self> {
        let buffered = whole_read || bytes != 0;
        let mut admission = state.admission.lock().unwrap_or_else(|e| e.into_inner());
        if admission.dispatches >= DISPATCH_LIMIT
            || (buffered && (admission.exclusive || bytes > STAGING_LIMIT - admission.staged))
        {
            return Err(too_large());
        }
        admission.dispatches += 1;
        admission.buffer_jobs += usize::from(buffered);
        admission.staged += bytes;
        Ok(Self {
            state: state.clone(),
            bytes,
            buffered,
            exclusive: false,
            allow_unbounded: false,
            charged: true,
        })
    }

    // Only an omitted-`maxBytes` whole-file read of a regular file can grow
    // beyond shared staging. The lane remains exclusive until delivery,
    // including time in the completion queue. A present `maxBytes`, even one
    // larger than the cap, never enters it. A confirmed FIFO never does either.
    fn grow_read(&mut self, bytes: usize) -> NativeResult<()> {
        self.charge(bytes, true)
    }

    /// Charge a FIFO read up to [`FIFO_STAGING_LIMIT`], not the full
    /// [`STAGING_LIMIT`]. The exclusive lane stays closed even when `maxBytes`
    /// was omitted, so one stalled FIFO cannot pin the shared staging budget.
    fn grow_read_fifo(&mut self, bytes: usize) -> NativeResult<()> {
        if bytes == 0 {
            return Ok(());
        }
        let next = self.bytes.checked_add(bytes).ok_or_else(too_large)?;
        if next > FIFO_STAGING_LIMIT {
            return Err(FsError::TooLarge {
                limit: FIFO_STAGING_LIMIT as u64,
                actual: Some(next as u64),
            });
        }
        self.charge(bytes, false)
    }

    fn charge(&mut self, bytes: usize, allow_exclusive: bool) -> NativeResult<()> {
        if bytes == 0 {
            return Ok(());
        }
        let mut admission = self
            .state
            .admission
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let total = admission.staged.checked_add(bytes).ok_or_else(too_large)?;
        let next = self.bytes.saturating_add(bytes);
        // Grant the lane only after the sole unbounded read has actually passed
        // the cap. Checking `self.bytes > STAGING_LIMIT` before that grant made
        // the lane unreachable; a bounded read is still refused here even alone.
        if next > STAGING_LIMIT || total > STAGING_LIMIT {
            let sole_unbounded = allow_exclusive
                && self.allow_unbounded
                && self.buffered
                && admission.buffer_jobs == 1;
            if !sole_unbounded {
                return Err(too_large());
            }
            admission.exclusive = true;
            self.exclusive = true;
        }
        admission.staged = total;
        self.bytes = next;
        Ok(())
    }
}
/// RAII permit for one async FIFO read. Dropped when the wait returns, including
/// on cancellation, so a rejected or finished read cannot pin the cap.
struct FifoPermit {
    state: Arc<FsState>,
}
impl FifoPermit {
    fn try_acquire(state: &Arc<FsState>) -> NativeResult<Self> {
        let acquired =
            state
                .fifo_reads
                .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                    (current < MAX_CONCURRENT_FIFO_READS).then_some(current + 1)
                });
        match acquired {
            Ok(_) => Ok(Self {
                state: state.clone(),
            }),
            Err(_) => Err(FsError::TooLarge {
                limit: MAX_CONCURRENT_FIFO_READS as u64,
                actual: None,
            }),
        }
    }
}
impl Drop for FifoPermit {
    fn drop(&mut self) {
        self.state.fifo_reads.fetch_sub(1, Ordering::AcqRel);
    }
}
impl Drop for Budget {
    fn drop(&mut self) {
        if !self.charged {
            return;
        }
        let mut admission = self
            .state
            .admission
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        admission.staged -= self.bytes;
        admission.buffer_jobs -= usize::from(self.buffered);
        admission.dispatches -= 1;
        if self.exclusive {
            admission.exclusive = false;
        }
    }
}
fn too_large() -> FsError {
    FsError::TooLarge {
        limit: STAGING_LIMIT as u64,
        actual: None,
    }
}
fn io_error(source: std::io::Error) -> FsError {
    match source.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound { source },
        std::io::ErrorKind::AlreadyExists => FsError::AlreadyExists { source },
        std::io::ErrorKind::PermissionDenied => FsError::PermissionDenied { source },
        std::io::ErrorKind::NotADirectory => FsError::NotADirectory { source },
        _ => FsError::Io {
            reason: "Filesystem operation failed".into(),
            source: Some(source),
        },
    }
}
fn throw(ctx: &Ctx<'_>, error: FsError) -> rquickjs::Error {
    if matches!(error, FsError::Aborted) {
        return crate::native::throw_coded_error(
            ctx,
            Some("AbortError"),
            error.code().as_str(),
            "Filesystem operation aborted",
        );
    }
    if matches!(error, FsError::SubdirectoryMove)
        && let Some(state) = ctx.userdata::<crate::vael::VaelState>()
        && let Some(module) = state.fs.borrow().as_ref()
        && let Ok(module) = module.clone().restore(ctx)
        && let Ok(class) = module.get::<_, Constructor>("SubdirectoryMoveError")
        && let Ok(value) = class.construct::<_, Value>((".", "."))
    {
        return ctx.throw(value);
    }
    crate::native::throw_coded_error(
        ctx,
        None,
        error.code().as_str(),
        "Filesystem operation failed",
    )
}
fn state(ctx: &Ctx<'_>) -> Result<Arc<FsState>> {
    Ok(ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?
        .fs_state
        .clone())
}

#[derive(Default)]
struct Request {
    path: String,
    to: String,
    data: Vec<u8>,
    options: Options,
    len: u64,
    position: f64,
    mode: u32,
    uid: Option<u32>,
    gid: Option<u32>,
    atime: f64,
    mtime: f64,
    exclusive: bool,
    cursor: usize,
    limit: usize,
    mask: Option<u32>,
    stream_open: bool,
}
#[derive(Default)]
struct Options {
    read: bool,
    write: bool,
    append: bool,
    truncate: bool,
    create: bool,
    create_new: bool,
    recursive: bool,
    overwrite: bool,
    sync: bool,
    preserve_timestamps: bool,
    follow_symlinks: bool,
    canonicalize: bool,
    include_files: bool,
    include_dirs: bool,
    include_symlinks: bool,
    max_depth: usize,
    max_bytes: Option<u64>,
    mode: Option<u32>,
    kind: Option<SymlinkKind>,
    dir: Option<PathBuf>,
    prefix: String,
    suffix: String,
}
fn snapshot<'js>(
    ctx: &Ctx<'js>,
    state: &Arc<FsState>,
    op: &str,
    obj: Object<'js>,
) -> Result<(Request, Budget)> {
    let opts: Option<Object> = obj.get("options")?;
    let mut o = Options::default();
    let mut max_bytes_specified = false;
    if let Some(opts) = opts {
        // A present key, including a non-integer, is not an omitted limit.
        // Parsing failure must not look like an unbounded whole-file read.
        max_bytes_specified = opts.contains_key("maxBytes")?;
        o = Options {
            read: opts.get::<_, Option<bool>>("read")?.unwrap_or(true),
            write: opts.get::<_, Option<bool>>("write")?.unwrap_or(false),
            append: opts.get::<_, Option<bool>>("append")?.unwrap_or(false),
            truncate: opts.get::<_, Option<bool>>("truncate")?.unwrap_or(false),
            create: opts.get::<_, Option<bool>>("create")?.unwrap_or(true),
            create_new: opts.get::<_, Option<bool>>("createNew")?.unwrap_or(false),
            recursive: opts.get::<_, Option<bool>>("recursive")?.unwrap_or(false),
            overwrite: opts.get::<_, Option<bool>>("overwrite")?.unwrap_or(false),
            sync: opts.get::<_, Option<bool>>("sync")?.unwrap_or(true),
            preserve_timestamps: opts
                .get::<_, Option<bool>>("preserveTimestamps")?
                .unwrap_or(false),
            follow_symlinks: opts
                .get::<_, Option<bool>>("followSymlinks")?
                .unwrap_or(false),
            canonicalize: opts.get::<_, Option<bool>>("canonicalize")?.unwrap_or(true),
            include_files: opts.get::<_, Option<bool>>("includeFiles")?.unwrap_or(true),
            include_dirs: opts.get::<_, Option<bool>>("includeDirs")?.unwrap_or(true),
            include_symlinks: opts
                .get::<_, Option<bool>>("includeSymlinks")?
                .unwrap_or(true),
            max_depth: opts
                .get::<_, Option<f64>>("maxDepth")?
                .map(|n| {
                    if n.is_finite() && n >= 0.0 {
                        n as usize
                    } else {
                        64
                    }
                })
                .unwrap_or(64)
                .min(64),
            max_bytes: opts.get::<_, Option<f64>>("maxBytes")?.map(|n| n as u64),
            mode: opts.get("mode")?,
            kind: match opts.get::<_, Option<String>>("type")?.as_deref() {
                Some("file") => Some(SymlinkKind::File),
                Some("dir") => Some(SymlinkKind::Dir),
                Some("junction") => Some(SymlinkKind::Junction),
                _ => None,
            },
            dir: opts.get::<_, Option<String>>("dir")?.map(PathBuf::from),
            prefix: opts.get::<_, Option<String>>("prefix")?.unwrap_or_default(),
            suffix: opts.get::<_, Option<String>>("suffix")?.unwrap_or_default(),
        };
    }
    let mut request = Request {
        path: obj.get::<_, Option<String>>("path")?.unwrap_or_default(),
        to: obj.get::<_, Option<String>>("to")?.unwrap_or_default(),
        data: Vec::new(),
        options: o,
        len: obj
            .get::<_, Option<f64>>("length")?
            .or(obj.get("len")?)
            .unwrap_or(0.) as u64,
        position: obj.get::<_, Option<f64>>("position")?.unwrap_or(0.),
        mode: obj.get::<_, Option<u32>>("mode")?.unwrap_or(0),
        uid: obj.get("uid")?,
        gid: obj.get("gid")?,
        atime: obj.get::<_, Option<f64>>("atime")?.unwrap_or(0.),
        mtime: obj.get::<_, Option<f64>>("mtime")?.unwrap_or(0.),
        exclusive: obj.get::<_, Option<bool>>("exclusive")?.unwrap_or(true),
        cursor: obj.get::<_, Option<usize>>("cursor")?.unwrap_or(0),
        limit: obj.get::<_, Option<usize>>("limit")?.unwrap_or(0),
        mask: obj.get("mask")?,
        stream_open: obj.get::<_, Option<bool>>("streamOpen")?.unwrap_or(false),
    };
    let reserve =
        |bytes, whole_read| Budget::reserve(state, bytes, whole_read).map_err(|e| throw(ctx, e));
    let value: Value = obj.get("data")?;
    let budget = if op == "walkClose" || op == "directoryClose" {
        Budget {
            state: state.clone(),
            bytes: 0,
            buffered: false,
            exclusive: false,
            allow_unbounded: false,
            charged: false,
        }
    } else if op == "read" || op == "readAt" {
        let len = usize::try_from(request.len).map_err(|_| throw(ctx, too_large()))?;
        reserve(len, false)?
    } else if !value.is_undefined() {
        crate::native::with_uint8_array_bytes(ctx, &value, "Expected Uint8Array", |bytes| {
            // Map errors after releasing the JS buffer borrow.
            Ok(
                Budget::reserve(state, bytes.len(), false).and_then(|budget| {
                    request
                        .data
                        .try_reserve_exact(bytes.len())
                        .map_err(|_| too_large())?;
                    request.data.extend_from_slice(bytes);
                    Ok(budget)
                }),
            )
        })?
        .map_err(|e| throw(ctx, e))?
    } else {
        let whole = matches!(op, "readFile" | "readTextFile");
        let mut budget = reserve(0, whole)?;
        // Sync and async both snapshot here. V8's `Request::allow_unbounded`
        // is the same omitted-`maxBytes` whole-file gate for both admits.
        budget.allow_unbounded = whole && !max_bytes_specified;
        budget
    };
    Ok((request, budget))
}

enum Output {
    Void,
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Bytes(Vec<u8>),
    Info(FsFileInfo),
    Entries(Vec<DirEntry>),
    Walk(Vec<WalkEntry>),
    Token {
        id: FileHandleId,
        path: String,
        read: bool,
        write: bool,
    },
}

fn read_staged(
    state: &Arc<FsState>,
    path: &str,
    max: Option<u64>,
    cancel: &AtomicBool,
    budget: &mut Budget,
) -> NativeResult<Output> {
    let id = if state.unrestricted_fast_path.load(Ordering::Acquire) {
        state.table.open(path, OpenHandleOptions::default())?
    } else {
        state
            .table
            .open_checked_nofollow(path, OpenHandleOptions::default())?
    };
    let _guard = FileToken {
        table: state.table.clone(),
        id,
        path: path.to_owned(),
        read: true,
        write: false,
    };
    let mut lease = state.table.acquire(id)?;
    // FS-05: the open is non-blocking (Unix); now reject any non-regular
    // target on the opened handle before reading.
    let info = lease.stat()?;
    if !info.is_file {
        return Err(FsError::InvalidArgument {
            reason: "target path must be a regular file",
        });
    }
    if let Some(limit) = max {
        let size = info.size;
        if size > limit {
            return Err(FsError::TooLarge {
                limit,
                actual: Some(size),
            });
        }
    }
    let mut bytes = Vec::new();
    loop {
        check(cancel)?;
        let remaining = max.map_or(u64::MAX, |limit| limit - bytes.len() as u64);
        // A bounded scratch read probes EOF without reserving result space.
        let amount = remaining.saturating_add(1).min(65536) as usize;
        let Some(chunk) = lease.read(amount)? else {
            break;
        };
        if let Some(limit) = max
            && chunk.len() as u64 > remaining
        {
            return Err(FsError::TooLarge {
                limit,
                actual: None,
            });
        }
        budget.grow_read(chunk.len())?;
        bytes
            .try_reserve_exact(chunk.len())
            .map_err(|_| too_large())?;
        bytes.extend_from_slice(&chunk);
    }
    check(cancel)?;
    Ok(Output::Bytes(bytes))
}
fn path_string(path: PathBuf) -> NativeResult<String> {
    path.into_os_string()
        .into_string()
        .map_err(|_| FsError::InvalidUtf8 {
            reason: "Invalid filename",
        })
}
fn check(cancel: &AtomicBool) -> NativeResult<()> {
    if cancel.load(Ordering::Acquire) {
        Err(FsError::Aborted)
    } else {
        Ok(())
    }
}

fn execute(
    state: &Arc<FsState>,
    op: &str,
    mut r: Request,
    cancel: &AtomicBool,
    budget: &mut Budget,
    allow_fifo: bool,
) -> NativeResult<Output> {
    check(cancel)?;
    // Runtime permission gate: a denial returns before any file or
    // directory is opened, read, stated, listed, created, truncated,
    // renamed, or removed.
    state.check_op(op, &mut r)?;
    let o = r.options;
    let p = &r.path;
    let to = &r.to;
    // The std helpers do not accept per-open permits. Reserve their peak
    // before any side effects: tree copy pins both directories per level
    // and may also open an enumeration handle. Move can fall back to copy.
    let slots = match op {
        "writeFile" | "writeTextFile" | "writeFileAtomic" | "mktemp" | "ensureFile"
        | "truncate" | "utimes" => 1,
        "copyFile" => 2,
        "cp" | "move" => 2 * (MAX_CP_DEPTH + 1) + 1,
        _ => 0,
    };
    let _reservations = (0..slots)
        .map(|_| state.table.reserve())
        .collect::<NativeResult<Vec<_>>>()?;
    let result = match op {
        "readFile" | "readTextFile" if allow_fifo => {
            // Worker-side whole-file reads may wait on a FIFO. Hold one table
            // slot for the call so FD accounting matches `read_staged`, and
            // charge buffer growth through the same staging budget. Sync
            // callers pass `allow_fifo = false` and keep the regular-file gate.
            // The permit is taken from the opened descriptor's own metadata,
            // inside the read, so a path stat cannot race the open.
            let _slot = state.table.reserve()?;
            // `on_fifo` runs only after `fstat` on the opened fd confirms a FIFO.
            // That read stays capped at `FIFO_STAGING_LIMIT` and never claims
            // `admission.exclusive`. A regular file with omitted `maxBytes`
            // still gets the sole exclusive lane. The flag is a `Cell` so the
            // two closures do not both need `&mut Budget`.
            let is_fifo = Cell::new(false);
            let bytes = if state.unrestricted_fast_path.load(Ordering::Acquire) {
                read_file_cancellable_with_fifo_guard(
                    p,
                    ReadOptions {
                        max_bytes: o.max_bytes,
                    },
                    Some(cancel),
                    true,
                    || {
                        is_fifo.set(true);
                        FifoPermit::try_acquire(state)
                    },
                    |delta| {
                        if is_fifo.get() {
                            budget.grow_read_fifo(delta)
                        } else {
                            budget.grow_read(delta)
                        }
                    },
                )?
            } else {
                read_file_checked_nofollow_cancellable_with_fifo_guard(
                    p,
                    ReadOptions {
                        max_bytes: o.max_bytes,
                    },
                    Some(cancel),
                    true,
                    || {
                        is_fifo.set(true);
                        FifoPermit::try_acquire(state)
                    },
                    |delta| {
                        if is_fifo.get() {
                            budget.grow_read_fifo(delta)
                        } else {
                            budget.grow_read(delta)
                        }
                    },
                )?
            };
            Output::Bytes(bytes)
        }
        "readFile" | "readTextFile" => read_staged(state, p, o.max_bytes, cancel, budget)?,
        "writeFile" | "writeTextFile" => {
            let write_options = WriteFileOptions {
                create: o.create,
                create_new: o.create_new,
                append: o.append,
                mode: o.mode,
                max_bytes: o.max_bytes,
            };
            if state.unrestricted_fast_path.load(Ordering::Acquire) {
                write_file_cancellable(p, &r.data, write_options, Some(cancel))?;
            } else {
                write_file_checked_nofollow_cancellable(p, &r.data, write_options, Some(cancel))?;
            }
            Output::Void
        }
        "writeFileAtomic" => {
            let atomic_options = AtomicFileOptions {
                sync: o.sync,
                overwrite: o.overwrite,
                mode: o.mode,
            };
            if state.unrestricted_fast_path.load(Ordering::Acquire) {
                write_file_atomic_cancellable(p, &r.data, atomic_options, Some(cancel))?;
            } else {
                write_file_atomic_checked_nofollow(
                    std::path::Path::new(p),
                    &r.data,
                    atomic_options,
                )?;
            }
            Output::Void
        }
        "stat" => Output::Info(if state.unrestricted_fast_path.load(Ordering::Acquire) {
            stat_rich(p)?
        } else {
            stat_checked_nofollow_rich(std::path::Path::new(p), true)?
        }),
        "lstat" => Output::Info(if state.unrestricted_fast_path.load(Ordering::Acquire) {
            lstat_rich(p)?
        } else {
            stat_checked_nofollow_rich(std::path::Path::new(p), false)?
        }),
        "isDir" => Output::Bool(if state.unrestricted_fast_path.load(Ordering::Acquire) {
            isdir(p)?
        } else {
            stat_checked_nofollow(std::path::Path::new(p), false)?.is_directory
        }),
        "isFile" => Output::Bool(if state.unrestricted_fast_path.load(Ordering::Acquire) {
            isfile(p)?
        } else {
            stat_checked_nofollow(std::path::Path::new(p), false)?.is_file
        }),
        "realpath" => Output::Text(path_string(realpath(p)?)?),
        "readlink" => Output::Text(if state.unrestricted_fast_path.load(Ordering::Acquire) {
            readlink(p)?
        } else {
            readlink_checked_nofollow(std::path::Path::new(p))?
                .to_string_lossy()
                .into_owned()
        }),
        "open" | "create" => {
            let open_options = OpenHandleOptions {
                read: o.read,
                write: o.write,
                append: o.append,
                truncate: o.truncate,
                create: o.create,
                create_new: o.create_new,
                mode: o.mode,
            };
            let id = if state.unrestricted_fast_path.load(Ordering::Acquire) {
                state.table.open(p, open_options)?
            } else {
                state.table.open_checked_nofollow(p, open_options)?
            };
            if r.stream_open
                && let Some(mode) = o.mode
                && let Err(error) = state.table.set_mode(id, mode)
            {
                let _ = state.table.finalize(id);
                return Err(error);
            }
            Output::Token {
                id,
                path: r.path.clone(),
                read: o.read,
                write: o.write || o.append,
            }
        }
        "directoryOpen" => {
            let granted_read = state
                .check_fs_resolved(
                    vaeljs_module_policy::permissions::FsVerb::Read,
                    p,
                    op,
                    false,
                )
                .is_ok();
            // Reserve the cursor slot before enumeration, and store at most the
            // caller's bound. The extra probe is never materialized.
            let slot = state.table.reserve()?;
            let id = state.next_cursor.fetch_add(1, Ordering::Relaxed);
            let mut entries = VecDeque::new();
            // Checked mode enumerates the pinned no-follow descriptor;
            // the fast path keeps the streaming std listing.
            let listing: Vec<DirEntry> = if state.unrestricted_fast_path.load(Ordering::Acquire) {
                let mut listed = Vec::new();
                for entry in std::fs::read_dir(p).map_err(io_error)? {
                    check(cancel)?;
                    let entry = entry.map_err(io_error)?;
                    let name =
                        entry
                            .file_name()
                            .into_string()
                            .map_err(|_| FsError::InvalidUtf8 {
                                reason: "Invalid filename",
                            })?;
                    let ty = entry.file_type().map_err(io_error)?;
                    listed.push(DirEntry {
                        name,
                        is_file: ty.is_file(),
                        is_directory: ty.is_dir(),
                        is_symlink: ty.is_symlink(),
                    });
                }
                listed
            } else {
                read_dir_checked_nofollow(std::path::Path::new(p))?
            };
            for entry in listing {
                check(cancel)?;
                if entries.len() >= r.limit.min(65536) {
                    return Err(too_large());
                }
                let child = std::path::Path::new(p).join(&entry.name);
                if !state.entry_visible(&child.to_string_lossy(), entry.is_directory, op) {
                    continue;
                }
                entries.push_back(entry);
            }
            state
                .cursors
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    id,
                    DirectoryCursor {
                        entries,
                        path: r.path.clone(),
                        granted_read,
                        _slot: slot,
                    },
                );
            Output::Number(id as f64)
        }
        "directoryRead" => {
            // Recheck the authorized directory path on every read so a
            // revocation after open denies subsequent batches.
            let (cursor_path, granted_read) = {
                let cursors = state.cursors.lock().unwrap_or_else(|e| e.into_inner());
                let cursor = cursors.get(&r.cursor).ok_or(FsError::BadResource)?;
                (cursor.path.clone(), cursor.granted_read)
            };
            state.check_fs_resolved(
                vaeljs_module_policy::permissions::FsVerb::List,
                &cursor_path,
                op,
                true,
            )?;
            if granted_read {
                state.check_fs(
                    vaeljs_module_policy::permissions::FsVerb::Read,
                    &cursor_path,
                    op,
                )?;
            }
            let mut cursors = state.cursors.lock().unwrap_or_else(|e| e.into_inner());
            let cursor = cursors.get_mut(&r.cursor).ok_or(FsError::BadResource)?;
            if r.limit == 0 && !cursor.entries.is_empty() {
                return Err(too_large());
            }
            // Re-filter at read time so entries denied after open (by
            // revocation) are never disclosed from the materialized cursor.
            let mut visible = VecDeque::new();
            let mut pending = std::mem::take(&mut cursor.entries);
            while let Some(entry) = pending.pop_front() {
                let child = std::path::Path::new(&cursor.path).join(&entry.name);
                if state.entry_visible(&child.to_string_lossy(), entry.is_directory, op) {
                    visible.push_back(entry);
                }
            }
            cursor.entries = pending;
            let count = visible.len().min(r.limit).min(256);
            let drained: Vec<DirEntry> = visible.drain(..count).collect();
            // Remaining visible entries stay buffered for the next batch;
            // denied entries were dropped during filtering above.
            cursor.entries = visible;
            Output::Entries(drained)
        }
        "directoryClose" => {
            state
                .cursors
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&r.cursor);
            Output::Void
        }
        "walkOpen" => {
            let slot = state.table.reserve()?;
            let fast = state.unrestricted_fast_path.load(Ordering::Acquire);
            let options = NativeWalkOptions {
                max_depth: o.max_depth,
                max_entries: 65_536,
                follow_symlinks: fast && o.follow_symlinks,
                canonicalize: o.canonicalize,
                include_files: o.include_files,
                include_dirs: o.include_dirs,
                include_symlinks: o.include_symlinks,
            };
            let granted_read = state
                .check_fs_resolved(
                    vaeljs_module_policy::permissions::FsVerb::Read,
                    p,
                    op,
                    false,
                )
                .is_ok();
            // Checked mode materializes eagerly from the retained
            // pinned root stack; never hand a pathname to NativeWalk.
            let source = if fast {
                WalkSource::Native(Box::new(NativeWalk::new(p, options)?))
            } else {
                WalkSource::Pinned {
                    entries: walk_checked_nofollow(std::path::Path::new(p), &options)?.into(),
                    last_dir: None,
                }
            };
            let cursor = state.next_walk.fetch_add(1, Ordering::Relaxed).max(1);
            state
                .walks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    cursor,
                    WalkCursor {
                        source,
                        pending_error: None,
                        path: r.path.clone(),
                        granted_read,
                        _slot: slot,
                    },
                );
            Output::Number(cursor as f64)
        }
        "walkSkip" => {
            let (cursor_path, granted_read) = {
                let walks = state.walks.lock().unwrap_or_else(|e| e.into_inner());
                let cursor = walks.get(&r.cursor).ok_or(FsError::BadResource)?;
                (cursor.path.clone(), cursor.granted_read)
            };
            state.check_fs_resolved(
                vaeljs_module_policy::permissions::FsVerb::List,
                &cursor_path,
                op,
                true,
            )?;
            if granted_read {
                state.check_fs(
                    vaeljs_module_policy::permissions::FsVerb::Read,
                    &cursor_path,
                    op,
                )?;
            }
            let mut walks = state.walks.lock().unwrap_or_else(|e| e.into_inner());
            let cursor = walks.get_mut(&r.cursor).ok_or(FsError::BadResource)?;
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
            Output::Void
        }
        "walkRead" => {
            let (cursor_path, granted_read) = {
                let walks = state.walks.lock().unwrap_or_else(|e| e.into_inner());
                let cursor = walks.get(&r.cursor).ok_or(FsError::BadResource)?;
                (cursor.path.clone(), cursor.granted_read)
            };
            state.check_fs_resolved(
                vaeljs_module_policy::permissions::FsVerb::List,
                &cursor_path,
                op,
                true,
            )?;
            if granted_read {
                state.check_fs(
                    vaeljs_module_policy::permissions::FsVerb::Read,
                    &cursor_path,
                    op,
                )?;
            }
            let mut walks = state.walks.lock().unwrap_or_else(|e| e.into_inner());
            let cursor = walks.get_mut(&r.cursor).ok_or(FsError::BadResource)?;
            if let Some(error) = cursor.pending_error.take() {
                return Err(error);
            }
            let mut entries = Vec::new();
            match &mut cursor.source {
                WalkSource::Native(walk) => {
                    let batch = walk.next_batch(r.limit.min(256));
                    for item in batch {
                        match item {
                            Ok(entry) => {
                                if !state.entry_visible(&entry.path, entry.is_directory, op) {
                                    continue;
                                }
                                entries.push(entry)
                            }
                            Err(error) => {
                                if entries.is_empty() {
                                    return Err(error.cause);
                                }
                                cursor.pending_error = Some(error.cause);
                                break;
                            }
                        }
                    }
                }
                WalkSource::Pinned {
                    entries: pinned,
                    last_dir,
                } => {
                    let limit = r.limit.min(256);
                    while entries.len() < limit {
                        let Some(entry) = pinned.pop_front() else {
                            break;
                        };
                        if !state.entry_visible(&entry.path, entry.is_directory, op) {
                            continue;
                        }
                        if entry.is_directory {
                            *last_dir = Some(entry.path.clone());
                        }
                        let is_directory = entry.is_directory;
                        entries.push(entry);
                        if is_directory {
                            break;
                        }
                    }
                }
            }
            Output::Walk(entries)
        }
        "walkClose" => {
            state
                .walks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&r.cursor);
            Output::Void
        }
        "cwd" => Output::Text(cwd()?),
        "uid" => uid()
            .map(|n| Output::Number(n as f64))
            .unwrap_or(Output::Null),
        "gid" => gid()
            .map(|n| Output::Number(n as f64))
            .unwrap_or(Output::Null),
        "umask" => Output::Number(umask(state.process, r.mask)? as f64),
        "mktemp" | "mkdtemp" => {
            let fast = state.unrestricted_fast_path.load(Ordering::Acquire);
            let mut opts = MakeTempOptions {
                dir: o.dir,
                prefix: o.prefix,
                suffix: o.suffix,
            };
            if !fast && opts.dir.is_none() && !p.is_empty() {
                opts.dir = Some(PathBuf::from(p));
            }
            Output::Text(path_string(if fast {
                if op == "mktemp" {
                    mktemp(opts)?
                } else {
                    mkdtemp(opts)?
                }
            } else if op == "mktemp" {
                mktemp_checked_nofollow(opts)?
            } else {
                mkdtemp_checked_nofollow(opts)?
            })?)
        }
        _ => {
            let fast = state.unrestricted_fast_path.load(Ordering::Acquire);
            let path = std::path::Path::new(p);
            let dest = std::path::Path::new(to);
            match op {
                "chmod" => {
                    if fast {
                        chmod(p, r.mode)?;
                    } else {
                        chmod_checked_nofollow(path, r.mode, true)?;
                    }
                }
                "chown" => {
                    if fast {
                        chown(p, r.uid, r.gid)?;
                    } else {
                        chown_checked_nofollow(path, r.uid, r.gid, true)?;
                    }
                }
                "truncate" => {
                    if fast {
                        truncate(p, r.len)?;
                    } else {
                        truncate_checked_nofollow(path, r.len)?;
                    }
                }
                "utimes" => {
                    if fast {
                        utime(p, r.atime, r.mtime)?;
                    } else {
                        utimes_checked_nofollow(path, r.atime, r.mtime, true)?;
                    }
                }
                "rm" => {
                    let remove_options = RemoveOptions {
                        recursive: o.recursive,
                    };
                    if fast {
                        rm(p, remove_options)?;
                    } else {
                        let mut authorize = state.checked_authorize(op);
                        remove_checked_nofollow_authorized(path, remove_options, &mut authorize)?;
                    }
                }
                "mkdir" => {
                    if fast {
                        mkdir_with_mode(p, o.recursive, o.mode)?;
                    } else {
                        mkdir_checked_nofollow(path, o.recursive, o.mode)?;
                    }
                }
                "rename" => {
                    if fast {
                        rename(p, to)?;
                    } else {
                        rename_checked_nofollow(path, dest)?;
                    }
                }
                "copyFile" => {
                    let copy_options = CopyOptions {
                        overwrite: o.overwrite,
                    };
                    if fast {
                        copy_file_with_options(p, to, copy_options)?;
                    } else {
                        copy_file_checked_nofollow(path, dest, copy_options)?;
                    }
                }
                "cp" => {
                    let tree_options = CopyTreeOptions {
                        overwrite: o.overwrite,
                        preserve_timestamps: o.preserve_timestamps,
                    };
                    if fast {
                        copy_entry(p, to, tree_options)?;
                    } else {
                        let mut authorize = state.checked_authorize(op);
                        copy_entry_checked_nofollow_authorized(
                            path,
                            dest,
                            tree_options,
                            &mut authorize,
                        )?;
                    }
                }
                "move" => {
                    let move_options = MoveOptions {
                        overwrite: o.overwrite,
                    };
                    if fast {
                        move_entry(p, to, move_options)?;
                    } else {
                        let mut authorize = state.checked_authorize(op);
                        move_checked_nofollow_authorized(path, dest, move_options, &mut authorize)?;
                    }
                }
                "link" => {
                    if fast {
                        link(p, to)?;
                    } else {
                        link_checked_nofollow(path, dest)?;
                    }
                }
                "symlink" => {
                    if fast {
                        symlink_with_options(p, to, o.kind)?;
                    } else {
                        symlink_checked_nofollow(path, dest, o.kind)?;
                    }
                }
                "ensureLink" => {
                    if fast {
                        ensure_link(p, to)?;
                    } else {
                        ensure_link_checked_nofollow(path, dest)?;
                    }
                }
                "ensureSymlink" => {
                    if fast {
                        ensure_symlink(p, to)?;
                    } else {
                        ensure_symlink_checked_nofollow(path, dest)?;
                    }
                }
                "ensureDir" => {
                    if fast {
                        ensure_dir(p)?;
                    } else {
                        ensure_dir_checked_nofollow(path)?;
                    }
                }
                "ensureFile" => {
                    if fast {
                        ensure_file(p)?;
                    } else {
                        ensure_file_checked_nofollow(path)?;
                    }
                }
                "emptyDir" => {
                    if fast {
                        empty_dir(p)?;
                    } else {
                        let mut authorize = state.checked_authorize(op);
                        empty_dir_checked_nofollow_authorized(path, &mut authorize)?;
                    }
                }
                _ => return Err(FsError::unsupported("filesystem operation")),
            }
            Output::Void
        }
    };
    Ok(result)
}

fn safe_position(position: f64) -> NativeResult<u64> {
    if !position.is_finite()
        || position.fract() != 0.0
        || position < 0.0
        || position > 9_007_199_254_740_991.0
    {
        return Err(FsError::InvalidArgument {
            reason: "position must be a non-negative safe integer",
        });
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(position as u64)
}

fn resource(
    mut lease: FileLease,
    op: &str,
    r: Request,
    cancel: &AtomicBool,
    asynchronous: bool,
) -> NativeResult<Output> {
    check(cancel)?;
    Ok(match op {
        "read" => match lease.read(r.len as usize)? {
            Some(b) => Output::Bytes(b),
            None => Output::Null,
        },
        "seek" => Output::Number(lease.seek(safe_position(r.position)?)? as f64),
        "readAt" => match lease.read_at(r.len as usize, safe_position(r.position)?)? {
            Some(b) => Output::Bytes(b),
            None => Output::Null,
        },
        "write" => Output::Number(lease.write(&r.data)? as f64),
        "stat" => Output::Info(lease.stat()?),
        "isTerminal" => Output::Bool(lease.is_terminal()?),
        _ => {
            match op {
                "sync" => lease.sync()?,
                "syncData" => lease.sync_data()?,
                "truncate" => lease.truncate(r.len)?,
                "utimes" => lease.utime(r.atime, r.mtime)?,
                "lock" if asynchronous => lease.lock_cancellable(r.exclusive, cancel)?,
                "lock" => lease.lock(r.exclusive)?,
                "unlock" => lease.unlock()?,
                "setRaw" => lease.set_raw()?,
                _ => return Err(FsError::unsupported("resource operation")),
            }
            Output::Void
        }
    })
}

fn info<'js>(ctx: &Ctx<'js>, m: FsFileInfo) -> Result<Object<'js>> {
    const SAFE: u64 = 9_007_199_254_740_991;
    if m.size > SAFE || m.dev > SAFE {
        return Err(throw(ctx, too_large()));
    }
    let obj = crate::native::new_null_proto_object(ctx)?;
    macro_rules! field {
        ($name:literal, $value:expr) => {
            obj.set($name, $value)?;
        };
    }
    field!("isFile", m.is_file);
    field!("isDirectory", m.is_directory);
    field!("isSymlink", m.is_symlink);
    field!("size", m.size as f64);
    field!("dev", m.dev as f64);
    field!("modifiedMs", m.modified_ms.map(|n| n as f64));
    field!("accessedMs", m.atime_ms.map(|n| n as f64));
    field!("createdMs", m.birthtime_ms.map(|n| n as f64));
    field!("readonly", m.readonly);
    field!("ino", m.ino.filter(|n| *n <= SAFE).map(|n| n as f64));
    field!("nlink", m.nlink.filter(|n| *n <= SAFE).map(|n| n as f64));
    field!("rdev", m.rdev.filter(|n| *n <= SAFE).map(|n| n as f64));
    field!(
        "blksize",
        m.blksize.filter(|n| *n <= SAFE).map(|n| n as f64)
    );
    field!("blocks", m.blocks.filter(|n| *n <= SAFE).map(|n| n as f64));
    field!("mode", m.mode);
    field!("uid", m.uid);
    field!("gid", m.gid);
    field!("isBlockDevice", m.is_block_device);
    field!("isCharDevice", m.is_char_device);
    field!("isFifo", m.is_fifo);
    field!("isSocket", m.is_socket);
    if let Some(ino) = m.ino {
        field!("identity", format!("{}:{ino}", m.dev));
    }
    Ok(obj)
}
fn output<'js>(ctx: &Ctx<'js>, state: &FsState, value: Output) -> Result<Value<'js>> {
    match value {
        Output::Void => Ok(Value::new_undefined(ctx.clone())),
        Output::Null => Ok(Value::new_null(ctx.clone())),
        Output::Bool(b) => b.into_js(ctx),
        Output::Number(n) => n.into_js(ctx),
        Output::Text(s) => s.into_js(ctx),
        Output::Bytes(b) => Ok(rquickjs::TypedArray::new(ctx.clone(), b)?.into_value()),
        Output::Info(m) => Ok(info(ctx, m)?.into_value()),
        Output::Token {
            id,
            path,
            read,
            write,
        } => Ok(Class::instance(
            ctx.clone(),
            FileToken {
                table: state.table.clone(),
                id,
                path,
                read,
                write,
            },
        )?
        .into_value()),
        Output::Entries(entries) => {
            let array = Array::new(ctx.clone())?;
            for (i, entry) in entries.into_iter().enumerate() {
                let obj = crate::native::new_null_proto_object(ctx)?;
                obj.set("name", entry.name)?;
                obj.set("isFile", entry.is_file)?;
                obj.set("isDirectory", entry.is_directory)?;
                obj.set("isSymlink", entry.is_symlink)?;
                array.set(i, obj)?;
            }
            Ok(array.into_value())
        }
        Output::Walk(entries) => {
            let array = Array::new(ctx.clone())?;
            for (i, entry) in entries.into_iter().enumerate() {
                let obj = crate::native::new_null_proto_object(ctx)?;
                obj.set("path", entry.path)?;
                obj.set("name", entry.name)?;
                obj.set("isFile", entry.is_file)?;
                obj.set("isDirectory", entry.is_directory)?;
                obj.set("isSymlink", entry.is_symlink)?;
                array.set(i, obj)?;
            }
            Ok(array.into_value())
        }
    }
}

fn sync<'js>(ctx: Ctx<'js>, op: String, request: Object<'js>) -> Result<Value<'js>> {
    let state = state(&ctx)?;
    let (request, mut budget) = snapshot(&ctx, &state, &op, request)?;
    let value = execute(
        &state,
        &op,
        request,
        &AtomicBool::new(false),
        &mut budget,
        false,
    )
    .map_err(|e| throw(&ctx, e))?;
    output(&ctx, &state, value)
}

fn cancellation<'js>(ctx: &Ctx<'js>, token: Option<Object<'js>>) -> Result<Arc<AtomicBool>> {
    let flag = Arc::new(AtomicBool::new(false));
    if let Some(token) = token {
        flag.store(token.get("aborted")?, Ordering::Release);
        let read = flag.clone();
        let write = flag.clone();
        token.prop(
            "aborted",
            Accessor::new(
                move || read.load(Ordering::Acquire),
                move |value: bool| {
                    write.store(value, Ordering::Release);
                },
            )
            .configurable(),
        )?;
    }
    let _ = ctx;
    Ok(flag)
}

fn dispatch<'js>(
    ctx: &Ctx<'js>,
    budget: Budget,
    cancel: Arc<AtomicBool>,
    work: impl FnOnce(&AtomicBool, &mut Budget) -> NativeResult<Output> + Send + 'static,
) -> Result<Value<'js>> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (cancel, work, budget);
        Err(throw(
            ctx,
            FsError::unsupported("native asynchronous filesystem"),
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let runtime = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut reactor = runtime.reactor.borrow_mut();
        let completions = reactor.completions_handle();
        let (id, promise) = reactor.create_promise(
            ctx,
            false,
            Some(crate::reactor::CancelHandle::Flag(cancel.clone())),
        )?;
        let job = Box::new(move || {
            let mut budget = budget;
            let result = work(&cancel, &mut budget);
            completions.push_resolve(
                id,
                Box::new(move |ctx| match result {
                    Ok(value) => Ok(crate::reactor::JsOutcome::Resolve(output(
                        ctx,
                        &budget.state,
                        value,
                    )?)),
                    Err(error) => {
                        let _ = throw(ctx, error);
                        Ok(crate::reactor::JsOutcome::Reject(ctx.catch()))
                    }
                }),
            );
        });
        if reactor.spawn_worker(job).is_err() {
            let _ = reactor.cancel_op(id);
            return Err(throw(ctx, too_large()));
        }
        Ok(promise.into_value())
    }
}
fn asynchronous<'js>(
    ctx: Ctx<'js>,
    op: String,
    request: Object<'js>,
    token: Option<Object<'js>>,
) -> Result<Value<'js>> {
    let state = state(&ctx)?;
    let (request, mut budget) = snapshot(&ctx, &state, &op, request)?;
    // Close must not depend on a fallible worker admission. Drop the cursor
    // against the handle table on this thread.
    if op == "walkClose" || op == "directoryClose" {
        return match execute(
            &state,
            &op,
            request,
            &AtomicBool::new(false),
            &mut budget,
            false,
        ) {
            Ok(value) => output(&ctx, &budget.state, value),
            Err(error) => Err(throw(&ctx, error)),
        };
    }
    let cancel = cancellation(&ctx, token)?;
    dispatch(&ctx, budget, cancel, move |cancel, budget| {
        execute(&state, &op, request, cancel, budget, true)
    })
}
fn resource_sync<'js>(
    ctx: Ctx<'js>,
    token: Class<'js, FileToken>,
    op: String,
    request: Object<'js>,
) -> Result<Value<'js>> {
    let state = state(&ctx)?;
    let token = token.borrow();
    if op == "close" {
        state.table.close(token.id).map_err(|e| throw(&ctx, e))?;
        return Ok(Value::new_undefined(ctx));
    }
    // Retained handles are rechecked against the live engine on every
    // operation other than close.
    state
        .check_handle(&token.path, token.read, token.write, &op)
        .map_err(|e| throw(&ctx, e))?;
    let lease = state.table.acquire(token.id).map_err(|e| throw(&ctx, e))?;
    let (request, _budget) = snapshot(&ctx, &state, &op, request)?;
    let result = resource(lease, &op, request, &AtomicBool::new(false), false)
        .map_err(|e| throw(&ctx, e))?;
    output(&ctx, &state, result)
}
fn resource_async<'js>(
    ctx: Ctx<'js>,
    token: Class<'js, FileToken>,
    op: String,
    request: Object<'js>,
    cancellation_token: Option<Object<'js>>,
) -> Result<Value<'js>> {
    let state = state(&ctx)?;
    // Acquire on the engine thread, never after the worker has been queued.
    {
        let borrowed = token.borrow();
        state
            .check_handle(&borrowed.path, borrowed.read, borrowed.write, &op)
            .map_err(|e| throw(&ctx, e))?;
    }
    let lease = state
        .table
        .acquire(token.borrow().id)
        .map_err(|e| throw(&ctx, e))?;
    let (request, budget) = snapshot(&ctx, &state, &op, request)?;
    let cancel = cancellation(&ctx, cancellation_token)?;
    dispatch(&ctx, budget, cancel, move |cancel, _| {
        resource(lease, &op, request, cancel, true)
    })
}

pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let host = crate::native::new_null_proto_object(ctx)?;
    host.set("sync", Function::new(ctx.clone(), sync)?)?;
    host.set("async", Function::new(ctx.clone(), asynchronous)?)?;
    host.set("resourceSync", Function::new(ctx.clone(), resource_sync)?)?;
    host.set("resourceAsync", Function::new(ctx.clone(), resource_async)?)?;
    // The opaque token itself is a native finalizer guard. It contains no
    // receiver/root; the facade's private WeakMap controls its reachability.
    host.set(
        "registerResource",
        Function::new(
            ctx.clone(),
            |_receiver: Object<'js>, _token: Class<'js, FileToken>| {},
        )?,
    )?;
    host.set("isWindows", cfg!(windows))?;
    let path_factory: Function = ctx.eval(vaeljs_builtins::fs::PATH_FACTORY_SOURCE)?;
    let path_host = crate::native::new_null_proto_object(ctx)?;
    path_host.set("isWindows", cfg!(windows))?;
    path_host.set(
        "readCwd",
        Function::new(ctx.clone(), |ctx: Ctx<'js>| {
            cwd().map_err(|e| throw(&ctx, e))
        })?,
    )?;
    let path: Object = path_factory.call((path_host,))?;
    let adapt: Function = ctx.eval(r#"(path => {
        const result = Object.create(null);
        for (const name of ["resolve","normalize","basename","join","isAbsolute","parse"]) result[name] = path[name];
        const parse = path.parse, normalize = path.normalize;
        const slice = Function.prototype.call.bind(String.prototype.slice);
        result.stripTrailing = value => {
            const root = parse(value).root;
            while (value.length > root.length && (value[value.length-1] === "/" ||
                (path.SEPARATOR === "\\" && value[value.length-1] === "\\"))) value = slice(value, 0, -1);
            return value || normalize(value);
        };
        return Object.freeze(result);
    })"#)?;
    host.set("path", adapt.call::<_, Object>((path,))?)?;
    crate::fs_hooks::install(ctx, host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finalizer_and_shutdown_defer_close_until_active_lease_drops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lease");
        let state = FsState::new(false);
        let id = state.table.create(&path).unwrap();
        let guard = FileToken {
            table: state.table.clone(),
            id,
            path: path.to_string_lossy().into_owned(),
            read: true,
            write: false,
        };
        let lease = state.table.acquire(id).unwrap();
        drop(guard);
        assert_eq!(state.table.len(), 1);
        assert!(matches!(state.table.acquire(id), Err(FsError::BadResource)));
        drop(lease);
        assert!(state.table.is_empty());
        let id = state.table.create(&path).unwrap();
        let lease = state.table.acquire(id).unwrap();
        state.close_all();
        assert_eq!(state.table.len(), 1);
        assert!(matches!(lease.stat(), Err(FsError::BadResource)));
        drop(lease);
        assert!(state.table.is_empty());
    }

    #[test]
    fn directory_cursor_zero_limit_overflow_eof_and_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(FsState::new(false));
        state.set_permissions(
            Arc::new(vaeljs_module_policy::permissions::PermissionEngine::allow_all()),
            dir.path().to_path_buf(),
        );
        let cancel = AtomicBool::new(false);
        let run = |op, request| {
            let mut budget = Budget::reserve(&state, 0, false)?;
            execute(&state, op, request, &cancel, &mut budget, false)
        };
        let request = || Request {
            path: dir.path().to_str().unwrap().into(),
            limit: 0,
            ..Default::default()
        };
        let Output::Number(cursor) = run("directoryOpen", request()).unwrap() else {
            panic!("cursor")
        };
        assert!(
            matches!(run("directoryRead", Request {cursor:cursor as usize,..Default::default()}),
            Ok(Output::Entries(entries)) if entries.is_empty())
        );
        run(
            "directoryClose",
            Request {
                cursor: cursor as usize,
                ..Default::default()
            },
        )
        .unwrap();
        std::fs::write(dir.path().join("entry"), []).unwrap();
        assert!(matches!(
            run("directoryOpen", request()),
            Err(FsError::TooLarge { .. })
        ));
        assert!(state.cursors.lock().unwrap().is_empty());
        assert!(state.table.is_empty());
        run(
            "directoryOpen",
            Request {
                limit: 1,
                ..request()
            },
        )
        .unwrap();
        state.close_all();
        assert!(state.cursors.lock().unwrap().is_empty());
        assert!(state.table.is_empty());
    }

    #[test]
    fn dispatch_and_staging_raii_recover_after_refusal() {
        let state = Arc::new(FsState::new(false));
        let mut guards = Vec::new();
        for _ in 0..DISPATCH_LIMIT {
            guards.push(Budget::reserve(&state, 0, false).unwrap());
        }
        assert!(matches!(
            Budget::reserve(&state, 0, false),
            Err(FsError::TooLarge { .. })
        ));
        drop(guards);
        let guard = Budget::reserve(&state, STAGING_LIMIT, false).unwrap();
        assert!(matches!(
            Budget::reserve(&state, 1, false),
            Err(FsError::TooLarge { .. })
        ));
        drop(guard);
        let admission = state.admission.lock().unwrap();
        assert_eq!(admission.dispatches, 0);
        assert_eq!(admission.buffer_jobs, 0);
        assert_eq!(admission.staged, 0);
        assert!(!admission.exclusive);
    }

    #[test]
    fn bounded_read_cannot_take_the_exclusive_lane() {
        let state = Arc::new(FsState::new(false));
        let mut bounded = Budget::reserve(&state, 0, true).unwrap();
        bounded.grow_read(STAGING_LIMIT).unwrap();
        assert!(matches!(
            bounded.grow_read(1),
            Err(FsError::TooLarge { .. })
        ));
        assert!(!state.admission.lock().unwrap().exclusive);
        drop(bounded);

        let other = Budget::reserve(&state, 1, false).unwrap();
        let mut crowded = Budget::reserve(&state, 0, true).unwrap();
        crowded.allow_unbounded = true;
        assert!(matches!(
            crowded.grow_read(STAGING_LIMIT),
            Err(FsError::TooLarge { .. })
        ));
        drop(other);
        drop(crowded);

        let mut unbounded = Budget::reserve(&state, 0, true).unwrap();
        unbounded.allow_unbounded = true;
        unbounded.grow_read(STAGING_LIMIT).unwrap();
        unbounded.grow_read(1).unwrap();
        assert!(state.admission.lock().unwrap().exclusive);
    }

    #[test]
    fn fifo_read_never_takes_the_exclusive_lane() {
        let state = Arc::new(FsState::new(false));
        let mut fifo = Budget::reserve(&state, 0, true).unwrap();
        fifo.allow_unbounded = true;
        fifo.grow_read_fifo(FIFO_STAGING_LIMIT).unwrap();
        let err = fifo.grow_read_fifo(1).unwrap_err();
        assert!(matches!(
            err,
            FsError::TooLarge { limit, .. } if limit == FIFO_STAGING_LIMIT as u64
        ));
        assert!(!state.admission.lock().unwrap().exclusive);
        drop(fifo);
        assert!(!state.admission.lock().unwrap().exclusive);
    }

    #[test]
    fn fifo_staging_is_capped_and_leaves_room_for_unrelated_io() {
        let state = Arc::new(FsState::new(false));
        let mut oversize = Budget::reserve(&state, 0, true).unwrap();
        let err = oversize.grow_read_fifo(FIFO_STAGING_LIMIT + 1).unwrap_err();
        assert!(matches!(
            err,
            FsError::TooLarge { limit, .. } if limit == FIFO_STAGING_LIMIT as u64
        ));
        drop(oversize);

        let mut first = Budget::reserve(&state, 0, true).unwrap();
        let mut second = Budget::reserve(&state, 0, true).unwrap();
        first.grow_read_fifo(FIFO_STAGING_LIMIT).unwrap();
        second.grow_read_fifo(FIFO_STAGING_LIMIT).unwrap();
        let err = first.grow_read_fifo(1).unwrap_err();
        assert!(matches!(
            err,
            FsError::TooLarge { limit, .. } if limit == FIFO_STAGING_LIMIT as u64
        ));
        let err = second.grow_read_fifo(1).unwrap_err();
        assert!(matches!(
            err,
            FsError::TooLarge { limit, .. } if limit == FIFO_STAGING_LIMIT as u64
        ));
        let free = STAGING_LIMIT - 2 * FIFO_STAGING_LIMIT;
        assert_eq!(free, 24 * 1024 * 1024);
        assert_eq!(
            state.admission.lock().unwrap().staged,
            2 * FIFO_STAGING_LIMIT
        );
        assert!(matches!(
            Budget::reserve(&state, free + 1, false),
            Err(FsError::TooLarge { .. })
        ));
        let unrelated = Budget::reserve(&state, free, false).unwrap();
        assert_eq!(state.admission.lock().unwrap().staged, STAGING_LIMIT);
        assert!(!state.admission.lock().unwrap().exclusive);
        drop(unrelated);
        drop(first);
        drop(second);
        let admission = state.admission.lock().unwrap();
        assert_eq!(admission.staged, 0);
        assert_eq!(admission.dispatches, 0);
        assert!(!admission.exclusive);
    }

    #[test]
    fn native_weak_finalization_reclaims_receiver_cycles_and_budget() {
        let dir = tempfile::tempdir().unwrap();
        let path = serde_json::to_string(dir.path().join("gc").to_str().unwrap()).unwrap();
        crate::Runtime::new()
            .unwrap()
            .run_source(
                "fs-gc.js",
                &format!(
                    r#"
            import {{createSync}} from "vael:fs";
            for (let pass=0;pass<3;pass++) {{
                (() => {{
                    for (let i=0;i<256;i++) {{
                        const f = createSync({path});
                        f.cycle = f;
                    }}
                }})();
                __vaeljsLiteGc();
            }}
            const file = createSync({path});
            file.close();
        "#
                ),
            )
            .unwrap();
    }
}
