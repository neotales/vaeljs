//! Incremental bounded preorder DFS. JS regex/filter policy belongs in the facade.
#![forbid(unsafe_code)]
use super::{
    error::map_io_error,
    parity::{limit, path_string, readdir_bounded},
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
struct Frame {
    path: PathBuf,
    depth: usize,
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
        let root_string = path_string(root)?;
        Ok(Self {
            root: root_string,
            options,
            stack: vec![Frame {
                path: root.into(),
                depth: 0,
            }],
            pending_descent: None,
            inspected: 0,
            queued: 1,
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
        self.pending_descent = None;
    }
    /// Return at most 256 entries and stop after the first failure.
    pub fn next_batch(&mut self, max_entries: usize) -> Vec<Result<WalkEntry, WalkError>> {
        let mut batch = Vec::new();
        for _ in 0..max_entries.min(256) {
            match self.next() {
                Some(item) => {
                    let failed = item.is_err();
                    batch.push(item);
                    if failed {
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
            if let Some(frame) = self.pending_descent.take() {
                let remaining = cap.saturating_sub(self.inspected + self.queued);
                let entries =
                    readdir_bounded(&frame.path, if frame.depth >= 64 { 0 } else { remaining })?;
                self.queued += entries.len();
                self.stack
                    .try_reserve(entries.len())
                    .map_err(|_| limit(cap))?;
                for entry in entries.into_iter().rev() {
                    self.stack.push(Frame {
                        path: frame.path.join(entry.name),
                        depth: frame.depth + 1,
                    });
                }
            }
            let Some(frame) = self.stack.pop() else {
                return Ok(None);
            };
            self.queued -= 1;
            if self.inspected >= cap {
                return Err(limit(cap));
            }
            self.inspected += 1;
            let link = std::fs::symlink_metadata(&frame.path).map_err(map_io_error)?;
            let meta = if self.options.follow_symlinks && link.file_type().is_symlink() {
                std::fs::metadata(&frame.path).map_err(map_io_error)?
            } else {
                link
            };
            let canonical = if self.options.follow_symlinks || meta.is_dir() {
                Some(std::fs::canonicalize(&frame.path).map_err(map_io_error)?)
            } else {
                None
            };
            if meta.is_dir() && frame.depth < self.options.max_depth {
                #[cfg(unix)]
                let new = {
                    use std::os::unix::fs::MetadataExt;
                    self.visited.insert((meta.dev(), meta.ino()))
                };
                #[cfg(not(unix))]
                let new = self.canonical_visited.insert(
                    canonical
                        .clone()
                        .ok_or(FsError::unsupported("directory identity"))?,
                );
                if new {
                    self.pending_descent = Some(Frame {
                        path: frame.path.clone(),
                        depth: frame.depth,
                    });
                }
            }
            let emitted_path = if self.options.follow_symlinks && self.options.canonicalize {
                canonical.unwrap_or(std::fs::canonicalize(&frame.path).map_err(map_io_error)?)
            } else {
                frame.path.clone()
            };
            let include = (meta.is_file() && self.options.include_files)
                || (meta.is_dir() && self.options.include_dirs)
                || (meta.file_type().is_symlink() && self.options.include_symlinks);
            if !include {
                continue;
            }
            if self.options.follow_symlinks
                && self.options.canonicalize
                && !self.emitted.insert(emitted_path.clone())
            {
                continue;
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
                is_file: meta.is_file(),
                is_directory: meta.is_dir(),
                is_symlink: meta.file_type().is_symlink(),
            }));
        }
    }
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
                Some(Err(WalkError {
                    root: self.root.clone(),
                    cause,
                }))
            }
        }
    }
}
