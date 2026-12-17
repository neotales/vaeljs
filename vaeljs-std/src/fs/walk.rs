//! Incremental bounded preorder DFS. JS regex/filter policy belongs in the facade.
#![forbid(unsafe_code)]
use super::{
    error::map_io_error,
    parity::{limit, path_string, readdir_bounded_budget},
    *,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// Backend traversal policy; requested depth beyond 64 remains bounded.
#[derive(Clone, Copy, Debug)]
pub struct NativeWalkOptions {
    /// Normal stopping depth; >64 retains hard-cap error behavior.
    pub max_depth: usize,
    /// Inspected-entry budget, clamped to 65,536.
    pub max_entries: usize,
    /// Follow links with directory identity cycle detection.
    pub follow_symlinks: bool,
    /// Emit canonical paths when following (default true).
    pub canonicalize: bool,
    /// Emit files (default true).
    pub include_files: bool,
    /// Emit directories (default true).
    pub include_dirs: bool,
    /// Emit links when not following (default true).
    pub include_symlinks: bool,
}
impl Default for NativeWalkOptions {
    fn default() -> Self {
        Self {
            max_depth: usize::MAX,
            max_entries: 65536,
            follow_symlinks: false,
            canonicalize: true,
            include_files: true,
            include_dirs: true,
            include_symlinks: true,
        }
    }
}
/// Owned strict-UTF-8 snapshot, ready for binding-side freezing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkEntry {
    /// Logical path or canonical when following with canonicalize enabled.
    pub path: String,
    /// Basename; filesystem root uses its root spelling.
    pub name: String,
    /// Regular-file classification.
    pub is_file: bool,
    /// Directory classification.
    pub is_directory: bool,
    /// Symlink classification; false when following.
    pub is_symlink: bool,
}
/// Deliberate path-bearing exception. Display is static; cause remains typed.
#[derive(Debug, thiserror::Error)]
#[error("filesystem walk failed")]
pub struct WalkError {
    /// Outer input root, explicit path-bearing exception to error redaction.
    pub root: String,
    /// Typed path-redacted underlying cause.
    #[source]
    pub cause: FsError,
}
impl WalkError {
    /// Stable code of the underlying cause.
    pub fn code(&self) -> FsErrorCode {
        self.cause.code()
    }
}
const MAX_WALK_BYTES: usize = 4 * 1024 * 1024;

struct Frame {
    path: PathBuf,
    depth: usize,
    bytes: usize,
    /// Canonical path recorded only once descent actually starts.
    canonical: Option<PathBuf>,
    #[cfg(unix)]
    ident: Option<(u64, u64)>,
    /// Child name relative to the pinned parent directory, when known.
    #[cfg(unix)]
    name: Option<std::ffi::OsString>,
    /// Child name used to verify this directory's NT final path.
    #[cfg(windows)]
    name: Option<String>,
    /// Parent directory NT final path. Charged in [`Frame::bytes`].
    #[cfg(windows)]
    parent_nt_path: Option<String>,
    /// Child classification from the parent's `FILE_FULL_DIR_INFO`.
    #[cfg(windows)]
    listed: Option<WinListed>,
}

#[cfg(windows)]
#[derive(Clone, Copy)]
struct WinListed {
    is_file: bool,
    is_dir: bool,
    is_reparse: bool,
}
/// One-directory-at-a-time snapshot stack, not a whole-tree materialization.
/// Drop immediately releases frames and visited identities. next_batch <=256.
pub struct NativeWalk {
    root: String,
    options: NativeWalkOptions,
    stack: Vec<Frame>,
    pending_descent: Option<Frame>,
    inspected: usize,
    queued: usize,
    queued_bytes: usize,
    retained_bytes: usize,
    /// Directory fds keyed by depth. At most 64 live fds.
    #[cfg(unix)]
    open_dirs: Vec<Option<std::fs::File>>,
    #[cfg(unix)]
    visited: HashSet<(u64, u64)>,
    #[cfg(not(unix))]
    canonical_visited: HashSet<PathBuf>,
    emitted: HashSet<PathBuf>,
    done: bool,
}
impl NativeWalk {
    /// Validation now; I/O begins only on next(). Bindings may defer this call.
    pub fn new(root: impl AsRef<Path>, options: NativeWalkOptions) -> Result<Self, FsError> {
        let root = root.as_ref();
        ops::validate_path(root)?;
        let normalized = if !options.follow_symlinks {
            lexical_normalize(root)
        } else {
            root.to_path_buf()
        };
        let root = normalized.as_path();
        let root_string = path_string(root)?;
        let root_bytes = root.as_os_str().len();
        if root_bytes > MAX_WALK_BYTES {
            return Err(limit(MAX_WALK_BYTES));
        }
        Ok(Self {
            root: root_string,
            options,
            stack: vec![Frame {
                path: root.into(),
                depth: 0,
                bytes: root_bytes,
                canonical: None,
                #[cfg(unix)]
                ident: None,
                #[cfg(unix)]
                name: None,
                #[cfg(windows)]
                name: None,
                #[cfg(windows)]
                parent_nt_path: None,
                #[cfg(windows)]
                listed: None,
            }],
            pending_descent: None,
            inspected: 0,
            queued: 1,
            queued_bytes: root_bytes,
            retained_bytes: 0,
            #[cfg(unix)]
            open_dirs: Vec::new(),
            #[cfg(unix)]
            visited: HashSet::new(),
            #[cfg(not(unix))]
            canonical_visited: HashSet::new(),
            emitted: HashSet::new(),
            done: false,
        })
    }
    /// Prune the last emitted directory before requesting another entry.
    /// Allows facade skip filters without losing backend budget accounting.
    pub fn skip_descendants(&mut self) {
        if let Some(frame) = self.pending_descent.take() {
            self.release_queued(frame.bytes);
        }
    }
    /// Return at most 256 entries and stop after the first failure.
    pub fn next_batch(&mut self, max_entries: usize) -> Vec<Result<WalkEntry, WalkError>> {
        let mut batch = Vec::new();
        for _ in 0..max_entries.min(256) {
            match self.next() {
                Some(item) => {
                    let failed = item.is_err();
                    // Stop after a directory so the caller can skip descendants
                    // before the next batch descends into them.
                    let directory = item.as_ref().is_ok_and(|entry| entry.is_directory);
                    batch.push(item);
                    if failed || directory {
                        break;
                    }
                }
                None => break,
            }
        }
        batch
    }
    fn step(&mut self) -> Result<Option<WalkEntry>, FsError> {
        loop {
            let cap = self.options.max_entries.min(65536);
            if let Some(mut frame) = self.pending_descent.take() {
                let canon_bytes = frame
                    .canonical
                    .as_ref()
                    .map(|path| path.as_os_str().len())
                    .unwrap_or(0);
                // Non-Unix identity reads `frame.canonical` before it is moved
                // into `emitted`. Taking it first leaves an empty slot.
                let visited = self.note_visit(&frame)?;
                // Move the canonical spelling. Cloning it would leave two live
                // copies while only the queued->retained transfer is charged.
                let canon = frame.canonical.take();
                if let Some(canon) = canon {
                    self.release_queued(canon_bytes);
                    self.retain_emitted(canon)?;
                }
                if !visited {
                    self.release_queued(frame.bytes.saturating_sub(canon_bytes));
                    continue;
                }
                let remaining = cap.saturating_sub(self.inspected + self.queued);
                let byte_budget = MAX_WALK_BYTES
                    .saturating_sub(self.queued_bytes.saturating_add(self.retained_bytes));
                let read = self.read_children(
                    &frame,
                    if frame.depth >= 64 { 0 } else { remaining },
                    byte_budget,
                )?;
                // The NT path is live while it is cloned onto each child. Charge
                // that one copy, then credit it when the local drops.
                #[cfg(windows)]
                let nt_live = read
                    .nt_final_path
                    .as_ref()
                    .map(|path| path.len())
                    .unwrap_or(0);
                #[cfg(windows)]
                {
                    self.reserve_walk_bytes(nt_live)?;
                    self.queued_bytes = self.queued_bytes.saturating_add(nt_live);
                }
                let names = read.names;
                self.queued += names.len();
                if self.stack.try_reserve(names.len()).is_err() {
                    #[cfg(windows)]
                    self.release_queued(nt_live);
                    return Err(limit(cap));
                }
                let mut push_err = None;
                for child in names.into_iter().rev() {
                    let child_path = frame.path.join(&child.name);
                    // The joined path is always retained. Unix also keeps the
                    // child name in a separate `OsString` until the frame drops.
                    // Windows keeps the child name and the parent's NT path.
                    #[cfg(unix)]
                    let bytes = child_path
                        .as_os_str()
                        .len()
                        .saturating_add(child.name.len());
                    #[cfg(windows)]
                    let parent_nt = read.nt_final_path.clone();
                    #[cfg(windows)]
                    let bytes = child_path
                        .as_os_str()
                        .len()
                        .saturating_add(child.name.len())
                        .saturating_add(parent_nt.as_ref().map(|path| path.len()).unwrap_or(0));
                    #[cfg(not(any(unix, windows)))]
                    let bytes = child_path.as_os_str().len();
                    if let Err(err) = self.reserve_walk_bytes(bytes) {
                        push_err = Some(err);
                        break;
                    }
                    self.queued_bytes = self.queued_bytes.saturating_add(bytes);
                    self.stack.push(Frame {
                        path: child_path,
                        depth: frame.depth + 1,
                        bytes,
                        canonical: None,
                        #[cfg(unix)]
                        ident: None,
                        #[cfg(unix)]
                        name: Some(child.name.into()),
                        #[cfg(windows)]
                        name: Some(child.name),
                        #[cfg(windows)]
                        parent_nt_path: parent_nt,
                        #[cfg(windows)]
                        listed: Some(child.kind),
                    });
                }
                #[cfg(windows)]
                self.release_queued(nt_live);
                if let Some(err) = push_err {
                    return Err(err);
                }
                self.release_queued(frame.bytes.saturating_sub(canon_bytes));
            }
            let Some(frame) = self.stack.pop() else {
                return Ok(None);
            };
            #[cfg(unix)]
            self.trim_open_dirs(frame.depth);
            self.queued -= 1;
            self.release_queued(frame.bytes);
            if self.inspected >= cap {
                return Err(limit(cap));
            }
            self.inspected += 1;
            let seen = self.classify(&frame)?;
            let followed = if self.options.follow_symlinks && seen.is_symlink {
                Some(std::fs::metadata(&frame.path).map_err(map_io_error)?)
            } else {
                seen.fallback.clone()
            };
            let is_file = followed
                .as_ref()
                .map(|m| m.is_file())
                .unwrap_or(seen.is_file);
            let is_dir = followed.as_ref().map(|m| m.is_dir()).unwrap_or(seen.is_dir);
            let is_symlink = if self.options.follow_symlinks && seen.is_symlink {
                false
            } else {
                seen.is_symlink
            };
            let canonical = if self.options.follow_symlinks && (self.options.canonicalize || is_dir)
            {
                Some(std::fs::canonicalize(&frame.path).map_err(map_io_error)?)
            } else {
                None
            };
            let mut descend = false;
            if is_dir && frame.depth < self.options.max_depth {
                // Identity is recorded when descent starts, not when the
                // directory is emitted. `walkSkip` can still prune this path
                // without suppressing a later alias.
                #[cfg(unix)]
                let ident = {
                    use std::os::unix::fs::MetadataExt;
                    let ident = if self.options.follow_symlinks && seen.is_symlink {
                        followed.as_ref().map(|m| (m.dev(), m.ino()))
                    } else {
                        seen.dev_ino
                            .or_else(|| followed.as_ref().map(|m| (m.dev(), m.ino())))
                    };
                    ident.filter(|id| !self.visited.contains(id))
                };
                #[cfg(not(unix))]
                let new = dir_is_new(self, &frame, canonical.as_deref())?;
                #[cfg(unix)]
                {
                    descend = ident.is_some();
                }
                #[cfg(not(unix))]
                {
                    descend = new;
                }
                if descend {
                    let bytes = queued_frame_bytes(
                        &frame.path,
                        #[cfg(unix)]
                        frame.name.as_deref(),
                        #[cfg(windows)]
                        frame.name.as_deref(),
                        #[cfg(windows)]
                        frame.parent_nt_path.as_deref(),
                        canonical.as_deref(),
                    );
                    self.reserve_walk_bytes(bytes)?;
                    self.queued_bytes = self.queued_bytes.saturating_add(bytes);
                    self.pending_descent = Some(Frame {
                        path: frame.path.clone(),
                        depth: frame.depth,
                        bytes,
                        canonical: canonical.clone(),
                        #[cfg(unix)]
                        ident,
                        #[cfg(unix)]
                        name: frame.name.clone(),
                        #[cfg(windows)]
                        name: frame.name.clone(),
                        #[cfg(windows)]
                        parent_nt_path: frame.parent_nt_path.clone(),
                        #[cfg(windows)]
                        listed: frame.listed,
                    });
                }
            }
            let emitted_path = if self.options.follow_symlinks && self.options.canonicalize {
                canonical.unwrap_or(std::fs::canonicalize(&frame.path).map_err(map_io_error)?)
            } else {
                frame.path.clone()
            };
            let include = (is_file && self.options.include_files)
                || (is_dir && self.options.include_dirs)
                || (is_symlink && self.options.include_symlinks);
            if !include {
                continue;
            }
            if self.options.follow_symlinks && self.options.canonicalize {
                let at_max_depth = frame.depth >= self.options.max_depth;
                if is_dir && !at_max_depth {
                    // Do not record a still-descendable alias until descent.
                    // `walkSkip` drops the pending frame, so pruning one alias
                    // cannot hide a later alias from the caller. An alias whose
                    // inode was already visited will not descend; record that
                    // spelling now so the same canonical path cannot be emitted
                    // again at the maxDepth boundary.
                    if self.emitted.contains(&emitted_path) {
                        continue;
                    }
                    if !descend {
                        self.retain_emitted(emitted_path.clone())?;
                    }
                } else if !self.retain_emitted(emitted_path.clone())? {
                    // Files and directories that will not be descended are
                    // retained now. Descendable directories wait for walkSkip.
                    // A duplicate is not emitted again.
                    continue;
                }
            }
            let name = emitted_path.file_name().unwrap_or(emitted_path.as_os_str());
            return Ok(Some(WalkEntry {
                path: path_string(&emitted_path)?,
                name: name
                    .to_str()
                    .ok_or(FsError::InvalidUtf8 {
                        reason: "entry name is not UTF-8",
                    })?
                    .into(),
                is_file,
                is_directory: is_dir,
                is_symlink,
            }));
        }
    }

    fn release_queued(&mut self, bytes: usize) {
        self.queued_bytes = self.queued_bytes.saturating_sub(bytes);
    }

    fn reserve_walk_bytes(&self, delta: usize) -> Result<(), FsError> {
        if self
            .queued_bytes
            .saturating_add(self.retained_bytes)
            .saturating_add(delta)
            > MAX_WALK_BYTES
        {
            return Err(limit(MAX_WALK_BYTES));
        }
        Ok(())
    }

    fn charge_retained(&mut self, bytes: usize) -> Result<(), FsError> {
        self.reserve_walk_bytes(bytes)?;
        self.retained_bytes = self.retained_bytes.saturating_add(bytes);
        Ok(())
    }

    /// Records `key` in `emitted` after charging its length.
    ///
    /// Returns `false` when `key` is already present; a duplicate is not
    /// charged again. The charge runs before the insert so a budget failure
    /// leaves `emitted` unchanged.
    fn retain_emitted(&mut self, key: PathBuf) -> Result<bool, FsError> {
        if self.emitted.contains(&key) {
            return Ok(false);
        }
        self.charge_retained(key.as_os_str().len())?;
        self.emitted.insert(key);
        Ok(true)
    }

    /// Records a non-Unix directory identity after charging its length.
    ///
    /// A duplicate is not charged. The charge runs before the insert so a
    /// budget failure leaves `canonical_visited` unchanged. Returns whether
    /// the identity was new.
    #[cfg(not(unix))]
    fn retain_canonical(&mut self, identity: PathBuf) -> Result<bool, FsError> {
        if self.canonical_visited.contains(&identity) {
            return Ok(false);
        }
        self.charge_retained(identity.as_os_str().len())?;
        self.canonical_visited.insert(identity);
        Ok(true)
    }

    #[cfg(unix)]
    fn trim_open_dirs(&mut self, depth: usize) {
        self.open_dirs.truncate(depth);
    }

    fn classify(&self, frame: &Frame) -> Result<Seen, FsError> {
        #[cfg(unix)]
        if !self.options.follow_symlinks
            && let (Some(name), Some(parent)) = (
                frame.name.as_deref(),
                frame
                    .depth
                    .checked_sub(1)
                    .and_then(|d| self.open_dirs.get(d)?.as_ref()),
            )
        {
            use std::os::fd::AsFd;
            let stat = super::ops::pinned::lstat(parent.as_fd(), Path::new(name))
                .map_err(|err| map_io_error(err.into()))?;
            let kind = rustix::fs::FileType::from_raw_mode(stat.st_mode);
            return Ok(Seen {
                is_file: kind == rustix::fs::FileType::RegularFile,
                is_dir: kind == rustix::fs::FileType::Directory,
                is_symlink: kind == rustix::fs::FileType::Symlink,
                #[cfg(unix)]
                dev_ino: Some((stat.st_dev as u64, stat.st_ino as u64)),
                fallback: None,
            });
        }
        #[cfg(windows)]
        if !self.options.follow_symlinks
            && let Some(listed) = frame.listed
        {
            return Ok(Seen {
                is_file: listed.is_file,
                is_dir: listed.is_dir,
                is_symlink: listed.is_reparse,
                fallback: None,
            });
        }
        let meta = std::fs::symlink_metadata(&frame.path).map_err(map_io_error)?;
        Ok(Seen {
            is_file: meta.is_file(),
            is_dir: meta.is_dir(),
            is_symlink: meta.file_type().is_symlink(),
            #[cfg(unix)]
            dev_ino: {
                use std::os::unix::fs::MetadataExt;
                Some((meta.dev(), meta.ino()))
            },
            fallback: Some(meta),
        })
    }

    fn note_visit(&mut self, frame: &Frame) -> Result<bool, FsError> {
        #[cfg(unix)]
        {
            let Some(ident) = frame.ident else {
                return Ok(true);
            };
            Ok(self.visited.insert(ident))
        }
        #[cfg(not(unix))]
        {
            #[cfg(windows)]
            if !self.options.follow_symlinks {
                if let Some(listed) = frame.listed {
                    if listed.is_reparse {
                        return Ok(false);
                    }
                    let identity = frame.path.clone();
                    return self.retain_canonical(identity);
                }
            }
            let identity = if self.options.canonicalize
                && let Some(canon) = &frame.canonical
            {
                canon.clone()
            } else {
                match host_dir_identity(&frame.path)? {
                    Some(path) => path,
                    None => return Ok(false),
                }
            };
            self.retain_canonical(identity)
        }
    }

    fn read_children(
        &mut self,
        frame: &Frame,
        cap: usize,
        max_bytes: usize,
    ) -> Result<ReadChildren, FsError> {
        #[cfg(unix)]
        if !self.options.follow_symlinks {
            let file = open_nofollow_dir(self, frame)?;
            let names = super::ops::pinned::sorted_names_budget(&file, cap, Some(max_bytes))?;
            if frame.depth < 64 {
                if self.open_dirs.len() <= frame.depth {
                    self.open_dirs.resize_with(frame.depth + 1, || None);
                }
                self.open_dirs[frame.depth] = Some(file);
            }
            return Ok(ReadChildren {
                names: names.into_iter().map(|name| ListedChild { name }).collect(),
            });
        }
        #[cfg(windows)]
        if !self.options.follow_symlinks {
            let listing = super::ops::readdir_nofollow_handle(
                &frame.path,
                frame.parent_nt_path.as_deref(),
                frame.name.as_deref(),
                cap,
                max_bytes,
            )?;
            return Ok(ReadChildren {
                names: listing
                    .children
                    .into_iter()
                    .map(|child| ListedChild {
                        name: child.name,
                        kind: WinListed {
                            is_file: child.is_file,
                            is_dir: child.is_dir,
                            is_reparse: child.is_reparse,
                        },
                    })
                    .collect(),
                nt_final_path: Some(listing.nt_final_path),
            });
        }
        // Unix follow, Windows follow, and hosts with neither pin API.
        let names = readdir_bounded_budget(&frame.path, cap, Some(max_bytes))?
            .into_iter()
            .map(|entry| ListedChild {
                name: entry.name,
                #[cfg(windows)]
                kind: WinListed {
                    is_file: false,
                    is_dir: false,
                    is_reparse: false,
                },
            })
            .collect();
        Ok(ReadChildren {
            names,
            #[cfg(windows)]
            nt_final_path: None,
        })
    }
}

/// Bytes retained by one queued frame: the path, any separate child name, and
/// a pending canonical spelling. Charged on push and credited on pop.
fn queued_frame_bytes(
    path: &Path,
    #[cfg(unix)] name: Option<&std::ffi::OsStr>,
    #[cfg(windows)] name: Option<&str>,
    #[cfg(windows)] parent_nt_path: Option<&str>,
    canonical: Option<&Path>,
) -> usize {
    let mut bytes = path.as_os_str().len();
    #[cfg(unix)]
    if let Some(name) = name {
        bytes = bytes.saturating_add(name.len());
    }
    #[cfg(windows)]
    if let Some(name) = name {
        bytes = bytes.saturating_add(name.len());
    }
    #[cfg(windows)]
    if let Some(parent_nt_path) = parent_nt_path {
        bytes = bytes.saturating_add(parent_nt_path.len());
    }
    if let Some(canonical) = canonical {
        bytes = bytes.saturating_add(canonical.as_os_str().len());
    }
    bytes
}

struct ListedChild {
    name: String,
    #[cfg(windows)]
    kind: WinListed,
}

struct ReadChildren {
    names: Vec<ListedChild>,
    #[cfg(windows)]
    nt_final_path: Option<String>,
}

struct Seen {
    is_file: bool,
    is_dir: bool,
    is_symlink: bool,
    #[cfg(unix)]
    dev_ino: Option<(u64, u64)>,
    fallback: Option<std::fs::Metadata>,
}

#[cfg(not(unix))]
fn dir_is_new(walk: &NativeWalk, frame: &Frame, canonical: Option<&Path>) -> Result<bool, FsError> {
    #[cfg(windows)]
    if !walk.options.follow_symlinks {
        if let Some(listed) = frame.listed {
            if listed.is_reparse || !listed.is_dir {
                return Ok(false);
            }
            return Ok(!walk.canonical_visited.contains(&frame.path));
        }
    }
    let identity = if walk.options.canonicalize {
        canonical.map(Path::to_path_buf)
    } else {
        None
    };
    let identity = match identity {
        Some(path) => Some(path),
        None => host_dir_identity(&frame.path)?,
    };
    Ok(identity.is_some_and(|path| !walk.canonical_visited.contains(&path)))
}

#[cfg(not(unix))]
fn host_dir_identity(path: &Path) -> Result<Option<PathBuf>, FsError> {
    let meta = std::fs::symlink_metadata(path).map_err(map_io_error)?;
    if super::ops::is_symlink_or_reparse(&meta) {
        return Ok(None);
    }
    Ok(Some(path.to_path_buf()))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            // Keep `..`. Collapsing it lexically turns `link/../target` into
            // `target` and skips the symlink the caller named.
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

#[cfg(unix)]
fn open_nofollow_dir(walk: &NativeWalk, frame: &Frame) -> Result<std::fs::File, FsError> {
    use std::os::fd::AsFd;
    use std::os::unix::fs::OpenOptionsExt;
    if let (Some(name), Some(parent)) = (
        frame.name.as_deref(),
        frame
            .depth
            .checked_sub(1)
            .and_then(|d| walk.open_dirs.get(d)?.as_ref()),
    ) {
        let file = super::ops::pinned::open_dir(parent.as_fd(), Path::new(name))
            .map_err(|err| map_io_error(err.into()))?;
        if let Some((dev, ino)) = frame.ident {
            use std::os::unix::fs::MetadataExt;
            let opened = file.metadata().map_err(map_io_error)?;
            if (opened.dev(), opened.ino()) != (dev, ino) {
                return Err(FsError::InvalidPath {
                    reason: "directory entry changed during operation",
                    source: None,
                });
            }
        }
        return Ok(file);
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&frame.path)
        .map_err(map_io_error)?;
    // The root has no parent descriptor. Compare the opened fd with the
    // `(dev, ino)` captured when the root was classified, same as a child.
    if let Some((dev, ino)) = frame.ident {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata().map_err(map_io_error)?;
        if (opened.dev(), opened.ino()) != (dev, ino) {
            return Err(FsError::InvalidPath {
                reason: "directory entry changed during operation",
                source: None,
            });
        }
    }
    Ok(file)
}
impl Iterator for NativeWalk {
    type Item = Result<WalkEntry, WalkError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.step() {
            Ok(Some(entry)) => Some(Ok(entry)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(cause) => {
                self.done = true;
                self.stack.clear();
                self.pending_descent = None;
                self.queued = 0;
                self.queued_bytes = 0;
                Some(Err(WalkError {
                    root: self.root.clone(),
                    cause,
                }))
            }
        }
    }
}
