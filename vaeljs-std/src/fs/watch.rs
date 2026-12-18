//! Native directory watching (Linux inotify) with explicit unsupported
//! fallback signalling for other platforms (NFS-05, NFS-30).
//!
//! [`FsNativeWatch::start`] fails with [`FsErrorCode::Unsupported`] on every
//! non-Linux target so engine watcher loops can fall back to their polling
//! snapshot implementation. On Linux the watcher registers one inotify watch
//! per directory (plus subdirectories when recursive) and reports events
//! without rescanning the tree. Trees deeper than `MAX_WATCH_DEPTH` or with
//! more than `MAX_WATCH_DIRS` directories fail at creation instead of being
//! silently truncated.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

use super::error::FsError;
#[cfg(target_os = "linux")]
use super::error::{FsErrorCode, map_io_error};

/// Maximum directory depth followed by a recursive native watch.
#[cfg(target_os = "linux")]
pub const MAX_WATCH_DEPTH: usize = 64;
/// Maximum number of directories watched by one native watcher.
#[cfg(target_os = "linux")]
pub const MAX_WATCH_DIRS: usize = 10_000;

/// One filesystem change reported by [`FsNativeWatch::poll_events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeWatchEvent {
    /// `"change"` for content/metadata changes, `"rename"` for
    /// creations, deletions, and moves.
    pub event_type: String,
    /// Path relative to the watched root using `/` separators, or `None`
    /// for events on the watched entry itself.
    pub filename: Option<String>,
}

/// Placeholder on non-Linux targets: [`FsNativeWatch::start`] always fails
/// with `Unsupported` there, so no instance can exist.
#[cfg(not(target_os = "linux"))]
pub struct FsNativeWatch {
    _private: (),
}

/// Linux inotify-backed watcher. Opaque; constructed by [`FsNativeWatch::start`].
#[cfg(target_os = "linux")]
pub struct FsNativeWatch {
    fd: std::fs::File,
    root: PathBuf,
    recursive: bool,
    /// Watch descriptor to absolute directory path.
    dirs: HashMap<i32, PathBuf>,
    /// Single pinned root descriptor for the whole watcher (SEC-M2):
    /// exactly one retained OS fd per watcher regardless of how many
    /// subdirectories are watched. Poll-time descent re-opens each
    /// component transiently from this fd via `openat(..., O_NOFOLLOW)`
    /// and drops intermediates immediately.
    root_fd: Option<std::fs::File>,
    /// Watch descriptor of the root itself when the target is a file.
    root_file_wd: Option<i32>,
    root_file_name: String,
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn inotify_init() -> Result<std::fs::File, FsError> {
    use std::os::fd::FromRawFd;
    // SAFETY: `inotify_init1` takes only flag bits and returns a new fd (or -1);
    // the returned fd is owned by the `File` constructed from it.
    let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if raw < 0 {
        return Err(map_io_error(std::io::Error::last_os_error()));
    }
    // SAFETY: `raw` is a freshly created inotify fd owned solely by this call.
    Ok(unsafe { std::fs::File::from_raw_fd(raw) })
}

#[cfg(target_os = "linux")]
const WATCH_MASK: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    // Never resolve a swapped-in symlink to its target tree (SEC-M9).
    | libc::IN_DONT_FOLLOW;

/// Maximum kernel events drained by one `poll_events` call. High churn
/// must not pin the polling thread (or OOM via an unbounded queue);
/// remaining events stay in the kernel queue for the next tick.
#[cfg(target_os = "linux")]
const MAX_EVENTS_PER_POLL: usize = 4096;

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn inotify_add(file: &std::fs::File, path: &Path, mask: u32) -> Result<i32, FsError> {
    use std::os::fd::{AsFd, AsRawFd};
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    let c_path = std::ffi::CStr::from_bytes_with_nul(&bytes).map_err(|_| FsError::InvalidPath {
        reason: "watch path contains a NUL byte",
        source: None,
    })?;
    // SAFETY: `file` is a live inotify fd and `c_path` is NUL-terminated for
    // the duration of the call.
    let wd = unsafe { libc::inotify_add_watch(file.as_fd().as_raw_fd(), c_path.as_ptr(), mask) };
    if wd < 0 {
        return Err(map_io_error(std::io::Error::last_os_error()));
    }
    Ok(wd)
}

/// Opens `path` as a directory without following a final symlink.
#[cfg(target_os = "linux")]
fn open_dir_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

/// True when `name` inside the pinned `parent` directory is a real
/// directory (classified via `statat` on the parent fd, never by
/// re-resolving a path — SEC-M9).
#[cfg(target_os = "linux")]
fn pinned_child_is_dir(parent: &std::fs::File, name: &Path) -> bool {
    use rustix::fd::AsFd as _;
    use rustix::fs::{AtFlags, FileType, statat};
    match statat(parent.as_fd(), name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => FileType::from_raw_mode(st.st_mode) == FileType::Directory,
        Err(_) => false,
    }
}

/// Opens `name` relative to a pinned parent fd without following symlinks
/// at the leaf (`openat(parent, O_RDONLY | O_DIRECTORY | O_NOFOLLOW |
/// O_CLOEXEC)`), so descent never re-resolves a full path.
#[cfg(target_os = "linux")]
fn open_dir_nofollow_at(parent: &std::fs::File, name: &Path) -> std::io::Result<std::fs::File> {
    use rustix::fd::AsFd as _;
    use rustix::fs::{Mode, OFlags, openat};
    Ok(openat(
        parent.as_fd(),
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(std::io::Error::from)?
    .into())
}

/// Transient races on newly discovered children (vanished, swapped for a
/// symlink, or replaced by a non-directory) must never kill the watcher.
/// `InvalidPath` covers a directory swapped out from under a concurrent
/// registration (SEC-M2.2).
#[cfg(target_os = "linux")]
fn is_transient_watch_error(err: &FsError) -> bool {
    matches!(
        err.code(),
        FsErrorCode::NotFound
            | FsErrorCode::FilesystemLoop
            | FsErrorCode::NotADirectory
            | FsErrorCode::InvalidPath
    )
}

impl FsNativeWatch {
    /// Starts watching `root` (a directory, or a single file). When
    /// `recursive` is set, every real subdirectory is watched too.
    ///
    /// Fails with [`FsErrorCode::Unsupported`] off Linux, and with
    /// [`FsErrorCode::TooLarge`] when a recursive tree exceeds the depth or
    /// directory caps (never silently truncated).
    pub fn start(root: &Path, recursive: bool) -> Result<Self, FsError> {
        #[cfg(target_os = "linux")]
        {
            Self::start_linux(root, recursive)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (root, recursive);
            Err(FsError::unsupported("native fs watching (inotify)"))
        }
    }

    /// Drains pending kernel events without blocking. Returns an empty vec
    /// when nothing changed. New subdirectories created inside a recursive
    /// watch gain their own watch automatically.
    pub fn poll_events(&mut self) -> Result<Vec<NativeWatchEvent>, FsError> {
        #[cfg(target_os = "linux")]
        {
            self.poll_linux()
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = self;
            Err(FsError::unsupported("native fs watching (inotify)"))
        }
    }

    #[cfg(target_os = "linux")]
    fn start_linux(root: &Path, recursive: bool) -> Result<Self, FsError> {
        let meta = std::fs::symlink_metadata(root).map_err(map_io_error)?;
        let file = inotify_init()?;
        let mut watch = Self {
            fd: file,
            root: root.to_path_buf(),
            recursive,
            dirs: HashMap::new(),
            root_fd: None,
            root_file_wd: None,
            root_file_name: root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            // Trust anchor: the caller-supplied root itself is opened
            // O_NOFOLLOW and verified; every descent below it is pinned
            // openat relative to an already-open parent descriptor.
            let root_file = open_dir_nofollow(root).map_err(map_io_error)?;
            {
                use std::os::unix::fs::MetadataExt as _;
                let opened = root_file.metadata().map_err(map_io_error)?;
                let classified = std::fs::symlink_metadata(root).map_err(map_io_error)?;
                if opened.dev() != classified.dev() || opened.ino() != classified.ino() {
                    return Err(FsError::InvalidPath {
                        reason: "watch directory changed during registration",
                        source: None,
                    });
                }
            }
            watch.register_dir(&root_file, root)?;
            if watch.recursive {
                watch.add_pinned_children(&root_file, root, 0)?;
            }
            // Retain ONLY this single root fd (SEC-M2): every
            // subdirectory watch was registered through transient
            // `openat` descriptors dropped after registration.
            watch.root_fd = Some(root_file);
        } else {
            let wd = inotify_add(&watch.fd, root, WATCH_MASK)?;
            watch.root_file_wd = Some(wd);
        }
        Ok(watch)
    }

    /// Registers an inotify watch on a pinned directory descriptor via
    /// `/proc/self/fd/{fd}` (mask without `IN_DONT_FOLLOW`, which is
    /// meaningless for a proc-fd path and would not watch the pinned
    /// inode directly). Fails closed (SEC-M2/REV-3): when
    /// `/proc/self/fd` is unavailable the error propagates instead of
    /// re-resolving an unpinned pathname.
    #[cfg(target_os = "linux")]
    fn inotify_add_pinned(
        file: &std::fs::File,
        inotify_fd: &std::fs::File,
    ) -> Result<i32, FsError> {
        use std::os::fd::AsRawFd as _;
        let proc_path = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        let mask = WATCH_MASK & !libc::IN_DONT_FOLLOW;
        inotify_add(inotify_fd, &proc_path, mask)
    }

    #[cfg(target_os = "linux")]
    fn register_dir(&mut self, pinned: &std::fs::File, dir_path: &Path) -> Result<i32, FsError> {
        let wd = Self::inotify_add_pinned(pinned, &self.fd)?;
        self.dirs.insert(wd, dir_path.to_path_buf());
        Ok(wd)
    }

    /// Descends component-by-component from the single pinned root fd
    /// to `relative` (empty = the root itself), dropping each
    /// intermediate descriptor immediately after moving to the next
    /// component. Only the returned leaf descriptor stays alive, and
    /// callers drop it after registration (SEC-M2).
    #[cfg(target_os = "linux")]
    fn open_pinned_descendant(&self, relative: &Path) -> Result<std::fs::File, FsError> {
        let root_fd = self.root_fd.as_ref().ok_or(FsError::InvalidPath {
            reason: "watch root is not a pinned directory",
            source: None,
        })?;
        let mut current = root_fd.try_clone().map_err(map_io_error)?;
        for comp in relative.components() {
            let std::path::Component::Normal(name) = comp else {
                return Err(FsError::InvalidPath {
                    reason: "watch descent component is not a plain name",
                    source: None,
                });
            };
            current = open_dir_nofollow_at(&current, Path::new(name)).map_err(map_io_error)?;
        }
        Ok(current)
    }

    /// Opens, verifies, registers, and (when recursive) descends into one
    /// child directory reached strictly relative to `parent`.
    #[cfg(target_os = "linux")]
    fn add_pinned_dir(
        &mut self,
        parent: &std::fs::File,
        name: &Path,
        dir_path: &Path,
        depth: usize,
    ) -> Result<i32, FsError> {
        if depth > MAX_WATCH_DEPTH || self.dirs.len() >= MAX_WATCH_DIRS {
            return Err(FsError::TooLarge {
                limit: MAX_WATCH_DIRS as u64,
                actual: None,
            });
        }
        // `openat(O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)`
        // atomically guarantees an open real directory without
        // following symlinks, so no post-open re-verification race
        // window exists (SEC-M2.2). `opened` is dropped when this
        // call returns — never retained in the watcher.
        let opened = open_dir_nofollow_at(parent, name).map_err(map_io_error)?;
        let wd = self.register_dir(&opened, dir_path)?;
        if self.recursive {
            self.add_pinned_children(&opened, dir_path, depth)?;
        }
        Ok(wd)
    }

    #[cfg(target_os = "linux")]
    fn add_pinned_children(
        &mut self,
        parent: &std::fs::File,
        dir_path: &Path,
        depth: usize,
    ) -> Result<(), FsError> {
        use std::os::unix::ffi::OsStringExt as _;
        // Enumerate through the pinned directory fd and classify each
        // child with statat/openat on that fd (SEC-M9): no full path is
        // ever re-resolved, so no symlink at any intermediate or leaf
        // component below the root is followed.
        for item in rustix::fs::Dir::read_from(parent).map_err(|e| map_io_error(e.into()))? {
            let item = match item {
                Ok(item) => item,
                Err(_) => continue,
            };
            let name = item.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let name = std::ffi::OsString::from_vec(name.to_bytes().to_vec());
            if !pinned_child_is_dir(parent, Path::new(&name)) {
                continue;
            }
            let child = dir_path.join(&name);
            match self.add_pinned_dir(parent, Path::new(&name), &child, depth + 1) {
                Ok(_) => {}
                Err(err) if is_transient_watch_error(&err) => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn poll_linux(&mut self) -> Result<Vec<NativeWatchEvent>, FsError> {
        use std::io::Read;
        let mut buf = [0u8; 16 * 1024];
        let mut raw_events: Vec<(i32, u32, String)> = Vec::new();
        loop {
            // Cap per-poll drain (SEC-M9): events already read into
            // `buf` are always fully parsed below (one read holds at
            // most ~1024 minimal events), and unread kernel events
            // remain queued for the next tick instead of being lost.
            if raw_events.len() >= MAX_EVENTS_PER_POLL {
                break;
            }
            match self.fd.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let mut offset = 0usize;
                    while offset + 16 <= n {
                        // inotify_event { i32 wd; u32 mask; u32 cookie; u32 len; }
                        let wd = i32::from_ne_bytes(
                            buf[offset..offset + 4].try_into().unwrap_or([0; 4]),
                        );
                        let mask = u32::from_ne_bytes(
                            buf[offset + 4..offset + 8].try_into().unwrap_or([0; 4]),
                        );
                        let len = u32::from_ne_bytes(
                            buf[offset + 12..offset + 16].try_into().unwrap_or([0; 4]),
                        ) as usize;
                        let name_start = offset + 16;
                        let name_end = (name_start + len).min(n);
                        let mut name = String::new();
                        if len > 0 && name_end > name_start {
                            let raw = &buf[name_start..name_end];
                            let raw = match raw.iter().position(|&b| b == 0) {
                                Some(end) => &raw[..end],
                                None => raw,
                            };
                            name = String::from_utf8_lossy(raw).into_owned();
                        }
                        if mask & libc::IN_Q_OVERFLOW != 0 {
                            return Err(FsError::Io {
                                reason: "watch event queue overflow".to_owned(),
                                source: None,
                            });
                        }
                        raw_events.push((wd, mask, name));
                        offset = name_start + len;
                    }
                    if n < buf.len() {
                        break;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(err) => return Err(map_io_error(err)),
            }
        }

        let mut events: Vec<NativeWatchEvent> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (wd, mask, name) in raw_events {
            if mask & libc::IN_IGNORED != 0 {
                self.dirs.remove(&wd);
                if self.root_file_wd == Some(wd) {
                    self.root_file_wd = None;
                }
                continue;
            }
            let event_type = if mask
                & (libc::IN_CREATE
                    | libc::IN_DELETE
                    | libc::IN_MOVED_FROM
                    | libc::IN_MOVED_TO
                    | libc::IN_DELETE_SELF
                    | libc::IN_MOVE_SELF)
                != 0
            {
                "rename"
            } else if mask & (libc::IN_MODIFY | libc::IN_CLOSE_WRITE | libc::IN_ATTRIB) != 0 {
                "change"
            } else {
                continue;
            };
            let mut filename: Option<String> = None;
            if self.root_file_wd == Some(wd) {
                if !self.root_file_name.is_empty() {
                    filename = Some(self.root_file_name.clone());
                }
            } else if let Some(dir) = self.dirs.get(&wd).cloned() {
                let rel_dir = dir
                    .strip_prefix(&self.root)
                    .unwrap_or(Path::new(""))
                    .to_string_lossy()
                    .replace('\\', "/");
                if name.is_empty() {
                    if !rel_dir.is_empty() {
                        filename = Some(rel_dir);
                    }
                } else if rel_dir.is_empty() {
                    filename = Some(name.clone());
                } else {
                    filename = Some(format!("{rel_dir}/{name}"));
                }
                // A newly created OR moved-in directory inside a
                // recursive watch must itself be watched, including
                // every descendant it arrived with (REV-6/SEC-M9).
                if self.recursive
                    && mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0
                    && mask & libc::IN_ISDIR != 0
                {
                    // Register the new child by descending
                    // component-by-component from the single pinned
                    // root fd (SEC-M2: no per-directory fd is
                    // retained); `parent_file` is a transient
                    // descriptor dropped after registration.
                    // Transient races — the child vanished, was swapped
                    // for a symlink (ELOOP), or is no longer a directory
                    // (ENOTDIR) — skip registration instead of aborting
                    // the whole poll and killing the watcher.
                    let rel_parent = dir
                        .strip_prefix(&self.root)
                        .unwrap_or(Path::new(""))
                        .to_path_buf();
                    let parent_result = self.open_pinned_descendant(&rel_parent);
                    match parent_result {
                        Ok(parent_file) => {
                            let depth = rel_parent.components().count();
                            let child = dir.join(&name);
                            let result = self.add_pinned_dir(
                                &parent_file,
                                Path::new(&name),
                                &child,
                                depth + 1,
                            );
                            match result {
                                Ok(_) => {}
                                Err(err) if is_transient_watch_error(&err) => {}
                                Err(err) => return Err(err),
                            }
                        }
                        Err(err) if is_transient_watch_error(&err) => {}
                        Err(err) => return Err(err),
                    }
                }
            } else {
                continue;
            }
            let key = (event_type.to_owned(), filename.clone());
            if seen.insert(key) {
                events.push(NativeWatchEvent {
                    event_type: event_type.to_owned(),
                    filename,
                });
            }
        }
        Ok(events)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn moved_in_directory_gains_recursive_watch() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let outside = base.path().join("outside");
        let inner = outside.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("file.txt"), b"before").unwrap();

        let mut watch = FsNativeWatch::start(&root, true).unwrap();
        std::fs::rename(&outside, root.join("moved")).unwrap();
        // Drain the move-in event; this must register `moved/` and
        // `moved/inner/` (existing descendants) with the watcher.
        let _ = watch.poll_events().unwrap();

        std::fs::write(root.join("moved/inner/file.txt"), b"after").unwrap();
        let mut found = false;
        for _ in 0..50 {
            let events = watch.poll_events().unwrap();
            if events.iter().any(|e| {
                e.filename
                    .as_deref()
                    .is_some_and(|f| f.contains("moved/inner/file.txt"))
            }) {
                found = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(found, "change inside moved-in directory was not reported");
    }

    #[test]
    fn recursive_watch_retains_single_pinned_root_fd() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("a/c")).unwrap();
        std::fs::create_dir_all(root.join("d/e")).unwrap();

        let watch = FsNativeWatch::start(&root, true).unwrap();
        // Many directories are watched (root, a, a/b, a/c, d, d/e),
        // yet the watcher retains exactly one pinned OS fd: the
        // root. `pinned_dirs` no longer exists, so this is a
        // compile-time guarantee backed by the runtime dir count.
        assert!(watch.dirs.len() >= 5, "dirs={}", watch.dirs.len());
        assert!(watch.root_fd.is_some());
    }
}
