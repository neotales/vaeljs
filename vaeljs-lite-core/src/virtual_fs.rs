//! Bounded in-memory virtual filesystem (`virtual-fs` feature) and safe
//! synchronous `vael:fs` virtual module surface for sandboxed / Wasm runtimes.
//!
//! All paths are POSIX paths rooted at `/`. Empty paths, NUL bytes, and `..`
//! traversal segments are rejected cleanly. Quotas enforce at most
//! [`MAX_VFS_FILES`] files, [`MAX_VFS_FILE_BYTES`] bytes per file, and
//! [`MAX_VFS_TOTAL_BYTES`] total bytes across all files.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;

#[cfg(not(feature = "vael-fs"))]
use std::cell::RefCell;
#[cfg(not(feature = "vael-fs"))]
use std::rc::Rc;

#[cfg(not(feature = "vael-fs"))]
use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result as JsResult, String as JsString, TypedArray,
    Value, function::Rest, module::ModuleDef, object::Property, qjs,
};

#[cfg(not(feature = "vael-fs"))]
use crate::native::{freeze_native, parse_options, with_uint8_array_bytes};

/// Canonical `vael:fs` module specifier served when `virtual-fs` is active and
/// `vael-fs` is disabled.
#[cfg(not(feature = "vael-fs"))]
pub(super) const SPECIFIER: &str = "vael:fs";

/// Named exports of the virtual `vael:fs` module, in property order.
#[cfg(not(feature = "vael-fs"))]
pub(super) const EXPORTS: &[&str] = &[
    "FsError",
    "readFile",
    "readTextFile",
    "writeFile",
    "writeTextFile",
    "writeFileAtomic",
    "appendFile",
    "exists",
    "stat",
    "readDir",
    "mkdir",
    "remove",
    "rename",
    "copyFile",
    "cwd",
];

/// Maximum number of files permitted in a [`VirtualFs`].
pub(crate) const MAX_VFS_FILES: usize = 128;
/// Maximum byte length permitted for a single file in a [`VirtualFs`].
pub(crate) const MAX_VFS_FILE_BYTES: usize = 1024 * 1024;
/// Maximum combined byte length permitted across all files in a [`VirtualFs`].
pub(crate) const MAX_VFS_TOTAL_BYTES: usize = 4 * 1024 * 1024;

#[cfg(not(feature = "vael-fs"))]
const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Stable machine-readable error codes matching `vael:fs`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "vael-fs", allow(dead_code))]
pub(crate) enum VfsErrorCode {
    NotFound,
    AlreadyExists,
    IsADirectory,
    NotADirectory,
    DirectoryNotEmpty,
    InvalidPath,
    InvalidArgument,
    InvalidUtf8,
    TooLarge,
}

impl VfsErrorCode {
    #[cfg(not(feature = "vael-fs"))]
    const fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "VAEL_FS_NOT_FOUND",
            Self::AlreadyExists => "VAEL_FS_ALREADY_EXISTS",
            Self::IsADirectory => "VAEL_FS_IS_A_DIRECTORY",
            Self::NotADirectory => "VAEL_FS_NOT_A_DIRECTORY",
            Self::DirectoryNotEmpty => "VAEL_FS_DIRECTORY_NOT_EMPTY",
            Self::InvalidPath => "VAEL_FS_INVALID_PATH",
            Self::InvalidArgument => "VAEL_FS_INVALID_ARGUMENT",
            Self::InvalidUtf8 => "VAEL_FS_INVALID_UTF8",
            Self::TooLarge => "VAEL_FS_TOO_LARGE",
        }
    }
}

/// Typed error produced by [`VirtualFs`] operations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct VfsError {
    code: VfsErrorCode,
    message: String,
}

impl VfsError {
    fn new(code: VfsErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn into_io_error(self) -> io::Error {
        let kind = match self.code {
            VfsErrorCode::NotFound => io::ErrorKind::NotFound,
            VfsErrorCode::AlreadyExists => io::ErrorKind::AlreadyExists,
            VfsErrorCode::IsADirectory => io::ErrorKind::IsADirectory,
            VfsErrorCode::NotADirectory => io::ErrorKind::NotADirectory,
            VfsErrorCode::DirectoryNotEmpty => io::ErrorKind::DirectoryNotEmpty,
            VfsErrorCode::InvalidPath | VfsErrorCode::InvalidArgument => {
                io::ErrorKind::InvalidInput
            }
            VfsErrorCode::InvalidUtf8 | VfsErrorCode::TooLarge => io::ErrorKind::InvalidData,
        };
        io::Error::new(kind, self.message)
    }
}

impl fmt::Display for VfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

#[cfg(not(feature = "vael-fs"))]
#[derive(Clone, Copy, Debug)]
struct VfsFileInfo {
    is_file: bool,
    is_directory: bool,
    size: u64,
}

#[cfg(not(feature = "vael-fs"))]
#[derive(Clone, Debug)]
struct VfsDirEntry {
    name: String,
    is_file: bool,
    is_directory: bool,
}

/// Bounded in-memory POSIX filesystem rooted at `/`.
#[derive(Clone, Debug)]
pub(crate) struct VirtualFs {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    #[cfg_attr(feature = "vael-fs", allow(dead_code))]
    total_bytes: usize,
}

impl VirtualFs {
    /// Normalizes a POSIX virtual path rooted at `/`, collapsing redundant `/`
    /// and `.` segments and rejecting empty paths, NUL bytes, and `..`
    /// traversal segments.
    pub(crate) fn normalize_path(raw: &str) -> std::result::Result<String, VfsError> {
        if raw.is_empty() {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "path must not be empty",
            ));
        }
        if raw.contains('\0') {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "path must not contain NUL bytes",
            ));
        }
        let mut segments = Vec::new();
        for seg in raw.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    return Err(VfsError::new(
                        VfsErrorCode::InvalidPath,
                        "path traversal (`..`) is not allowed",
                    ));
                }
                other => segments.push(other),
            }
        }
        if segments.is_empty() {
            Ok("/".to_owned())
        } else {
            Ok(format!("/{}", segments.join("/")))
        }
    }

    /// Resolves a relative or absolute ESM module specifier against `base`
    /// strictly inside `/`, allowing valid `..` segments that stay within `/`.
    pub(crate) fn resolve_module_path(
        base: &str,
        specifier: &str,
    ) -> std::result::Result<String, String> {
        if specifier.is_empty() {
            return Err("module specifier must not be empty".to_owned());
        }
        if specifier.contains('\0') {
            return Err("module specifier must not contain NUL bytes".to_owned());
        }
        let mut segments: Vec<&str> = if specifier.starts_with('/') {
            Vec::new()
        } else {
            let trimmed = base.strip_prefix('/').unwrap_or(base);
            let mut base_segs: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
            let _ = base_segs.pop();
            base_segs
        };
        for seg in specifier.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    if segments.pop().is_none() {
                        return Err("cannot traverse outside virtual filesystem root".to_owned());
                    }
                }
                other => segments.push(other),
            }
        }
        if segments.is_empty() {
            Err("resolved module path cannot be root directory `/`".to_owned())
        } else {
            Ok(format!("/{}", segments.join("/")))
        }
    }

    /// Builds a bounded [`VirtualFs`] from an initial map of files.
    pub(crate) fn new(initial: BTreeMap<String, Vec<u8>>) -> std::result::Result<Self, VfsError> {
        let mut dirs = BTreeSet::new();
        dirs.insert("/".to_owned());
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut total_bytes = 0usize;

        for (raw_path, bytes) in initial {
            let norm = Self::normalize_path(&raw_path)?;
            if norm == "/" {
                return Err(VfsError::new(
                    VfsErrorCode::IsADirectory,
                    "cannot insert `/` as a file",
                ));
            }
            if bytes.len() > MAX_VFS_FILE_BYTES {
                return Err(VfsError::new(
                    VfsErrorCode::TooLarge,
                    format!("virtual file exceeds maximum size of {MAX_VFS_FILE_BYTES} bytes"),
                ));
            }
            if dirs.contains(&norm) {
                return Err(VfsError::new(
                    VfsErrorCode::IsADirectory,
                    "virtual file path conflicts with directory",
                ));
            }
            let existing_len = files.get(&norm).map_or(0, Vec::len);
            if !files.contains_key(&norm) && files.len() >= MAX_VFS_FILES {
                return Err(VfsError::new(
                    VfsErrorCode::TooLarge,
                    format!("virtual filesystem exceeds maximum of {MAX_VFS_FILES} files"),
                ));
            }
            let next_total = total_bytes
                .checked_sub(existing_len)
                .and_then(|v| v.checked_add(bytes.len()))
                .ok_or_else(|| {
                    VfsError::new(VfsErrorCode::TooLarge, "virtual filesystem size overflow")
                })?;
            if next_total > MAX_VFS_TOTAL_BYTES {
                return Err(VfsError::new(
                    VfsErrorCode::TooLarge,
                    format!(
                        "virtual filesystem exceeds maximum total size of {MAX_VFS_TOTAL_BYTES} bytes"
                    ),
                ));
            }

            // Ensure all ancestor directories exist and do not collide with files.
            let mut cursor = String::new();
            let parts: Vec<&str> = norm[1..].split('/').collect();
            for part in &parts[..parts.len().saturating_sub(1)] {
                cursor.push('/');
                cursor.push_str(part);
                if files.contains_key(&cursor) {
                    return Err(VfsError::new(
                        VfsErrorCode::NotADirectory,
                        "path component is a file, not a directory",
                    ));
                }
                dirs.insert(cursor.clone());
            }

            total_bytes = next_total;
            files.insert(norm, bytes);
        }

        Ok(Self {
            files,
            dirs,
            total_bytes,
        })
    }

    /// Returns whether a regular file exists at the already-normalized or raw path.
    pub(crate) fn exists_file(&self, path: &str) -> bool {
        Self::normalize_path(path)
            .map(|norm| self.files.contains_key(&norm))
            .unwrap_or(false)
    }

    /// Returns a cloned snapshot of all files in the virtual filesystem.
    pub(crate) fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        self.files.clone()
    }

    /// Reads the raw bytes of a file at `path`, enforcing an optional byte limit.
    pub(crate) fn read_file(
        &self,
        path: &str,
        max_bytes: Option<u64>,
    ) -> std::result::Result<Vec<u8>, VfsError> {
        let norm = Self::normalize_path(path)?;
        if self.dirs.contains(&norm) {
            return Err(VfsError::new(
                VfsErrorCode::IsADirectory,
                "target path is a directory",
            ));
        }
        let Some(bytes) = self.files.get(&norm) else {
            return Err(VfsError::new(
                VfsErrorCode::NotFound,
                "filesystem entry not found",
            ));
        };
        if let Some(limit) = max_bytes
            && (bytes.len() as u64) > limit
        {
            return Err(VfsError::new(
                VfsErrorCode::TooLarge,
                "file exceeds configured maxBytes limit",
            ));
        }
        Ok(bytes.clone())
    }
}

#[cfg(not(feature = "vael-fs"))]
impl VirtualFs {
    fn parent_dir(norm: &str) -> &str {
        match norm.rfind('/') {
            Some(0) | None => "/",
            Some(pos) => &norm[..pos],
        }
    }

    fn ensure_parent_dir(&self, norm: &str) -> std::result::Result<(), VfsError> {
        let parent = Self::parent_dir(norm);
        if self.files.contains_key(parent) {
            return Err(VfsError::new(
                VfsErrorCode::NotADirectory,
                "parent path component is not a directory",
            ));
        }
        if !self.dirs.contains(parent) {
            return Err(VfsError::new(
                VfsErrorCode::NotFound,
                "parent directory not found",
            ));
        }
        Ok(())
    }

    fn read_text_file(
        &self,
        path: &str,
        max_bytes: Option<u64>,
    ) -> std::result::Result<String, VfsError> {
        let bytes = self.read_file(path, max_bytes)?;
        String::from_utf8(bytes)
            .map_err(|_| VfsError::new(VfsErrorCode::InvalidUtf8, "file is not valid UTF-8"))
    }

    fn write_file(
        &mut self,
        path: &str,
        bytes: &[u8],
        create: bool,
        create_new: bool,
        append: bool,
    ) -> std::result::Result<(), VfsError> {
        if create_new && append {
            return Err(VfsError::new(
                VfsErrorCode::InvalidArgument,
                "createNew and append cannot both be true",
            ));
        }
        let norm = Self::normalize_path(path)?;
        if norm == "/" || self.dirs.contains(&norm) {
            return Err(VfsError::new(
                VfsErrorCode::IsADirectory,
                "target path is a directory",
            ));
        }
        self.ensure_parent_dir(&norm)?;

        if let Some(existing) = self.files.get(&norm) {
            if create_new {
                return Err(VfsError::new(
                    VfsErrorCode::AlreadyExists,
                    "filesystem entry already exists",
                ));
            }
            let old_len = existing.len();
            let new_len = if append {
                old_len.checked_add(bytes.len()).ok_or_else(|| {
                    VfsError::new(VfsErrorCode::TooLarge, "virtual file size overflow")
                })?
            } else {
                bytes.len()
            };
            if new_len > MAX_VFS_FILE_BYTES {
                return Err(VfsError::new(
                    VfsErrorCode::TooLarge,
                    format!("virtual file exceeds maximum size of {MAX_VFS_FILE_BYTES} bytes"),
                ));
            }
            let next_total = self
                .total_bytes
                .checked_sub(old_len)
                .and_then(|v| v.checked_add(new_len))
                .ok_or_else(|| {
                    VfsError::new(VfsErrorCode::TooLarge, "virtual filesystem size overflow")
                })?;
            if next_total > MAX_VFS_TOTAL_BYTES {
                return Err(VfsError::new(
                    VfsErrorCode::TooLarge,
                    format!(
                        "virtual filesystem exceeds maximum total size of {MAX_VFS_TOTAL_BYTES} bytes"
                    ),
                ));
            }
            if let Some(target) = self.files.get_mut(&norm) {
                if append {
                    target.extend_from_slice(bytes);
                } else {
                    target.clear();
                    target.extend_from_slice(bytes);
                }
            }
            self.total_bytes = next_total;
            return Ok(());
        }

        if !create && !create_new {
            return Err(VfsError::new(
                VfsErrorCode::NotFound,
                "filesystem entry not found",
            ));
        }
        if self.files.len() >= MAX_VFS_FILES {
            return Err(VfsError::new(
                VfsErrorCode::TooLarge,
                format!("virtual filesystem exceeds maximum of {MAX_VFS_FILES} files"),
            ));
        }
        if bytes.len() > MAX_VFS_FILE_BYTES {
            return Err(VfsError::new(
                VfsErrorCode::TooLarge,
                format!("virtual file exceeds maximum size of {MAX_VFS_FILE_BYTES} bytes"),
            ));
        }
        let next_total = self.total_bytes.checked_add(bytes.len()).ok_or_else(|| {
            VfsError::new(VfsErrorCode::TooLarge, "virtual filesystem size overflow")
        })?;
        if next_total > MAX_VFS_TOTAL_BYTES {
            return Err(VfsError::new(
                VfsErrorCode::TooLarge,
                format!(
                    "virtual filesystem exceeds maximum total size of {MAX_VFS_TOTAL_BYTES} bytes"
                ),
            ));
        }
        self.total_bytes = next_total;
        self.files.insert(norm, bytes.to_vec());
        Ok(())
    }

    fn write_file_atomic(
        &mut self,
        path: &str,
        bytes: &[u8],
        overwrite: bool,
    ) -> std::result::Result<(), VfsError> {
        if path.ends_with('/') || path == "." || path.ends_with("/.") {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "atomic write target must name a file",
            ));
        }
        self.write_file(path, bytes, true, !overwrite, false)
    }

    fn append_file(&mut self, path: &str, bytes: &[u8]) -> std::result::Result<(), VfsError> {
        self.write_file(path, bytes, true, false, true)
    }

    fn exists(&self, path: &str) -> std::result::Result<bool, VfsError> {
        let norm = Self::normalize_path(path)?;
        Ok(self.files.contains_key(&norm) || self.dirs.contains(&norm))
    }

    fn stat(&self, path: &str) -> std::result::Result<VfsFileInfo, VfsError> {
        let norm = Self::normalize_path(path)?;
        if self.dirs.contains(&norm) {
            return Ok(VfsFileInfo {
                is_file: false,
                is_directory: true,
                size: 0,
            });
        }
        if let Some(bytes) = self.files.get(&norm) {
            return Ok(VfsFileInfo {
                is_file: true,
                is_directory: false,
                size: bytes.len() as u64,
            });
        }
        Err(VfsError::new(
            VfsErrorCode::NotFound,
            "filesystem entry not found",
        ))
    }

    fn read_dir(&self, path: &str) -> std::result::Result<Vec<VfsDirEntry>, VfsError> {
        let norm = Self::normalize_path(path)?;
        if self.files.contains_key(&norm) {
            return Err(VfsError::new(
                VfsErrorCode::NotADirectory,
                "target path is not a directory",
            ));
        }
        if !self.dirs.contains(&norm) {
            return Err(VfsError::new(VfsErrorCode::NotFound, "directory not found"));
        }
        let prefix = if norm == "/" {
            "/".to_owned()
        } else {
            format!("{norm}/")
        };
        let mut entries = Vec::new();
        for dir in &self.dirs {
            if let Some(rest) = dir.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                entries.push(VfsDirEntry {
                    name: rest.to_owned(),
                    is_file: false,
                    is_directory: true,
                });
            }
        }
        for file in self.files.keys() {
            if let Some(rest) = file.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                entries.push(VfsDirEntry {
                    name: rest.to_owned(),
                    is_file: true,
                    is_directory: false,
                });
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    fn mkdir(&mut self, path: &str, recursive: bool) -> std::result::Result<(), VfsError> {
        let norm = Self::normalize_path(path)?;
        if norm == "/" {
            if recursive {
                return Ok(());
            }
            return Err(VfsError::new(
                VfsErrorCode::AlreadyExists,
                "directory already exists",
            ));
        }
        if self.files.contains_key(&norm) {
            return Err(VfsError::new(
                VfsErrorCode::AlreadyExists,
                "filesystem entry already exists",
            ));
        }
        if self.dirs.contains(&norm) {
            if recursive {
                return Ok(());
            }
            return Err(VfsError::new(
                VfsErrorCode::AlreadyExists,
                "directory already exists",
            ));
        }
        if !recursive {
            self.ensure_parent_dir(&norm)?;
            self.dirs.insert(norm);
            return Ok(());
        }
        let mut cursor = String::new();
        for part in norm[1..].split('/') {
            cursor.push('/');
            cursor.push_str(part);
            if self.files.contains_key(&cursor) {
                return Err(VfsError::new(
                    VfsErrorCode::NotADirectory,
                    "path component is not a directory",
                ));
            }
            self.dirs.insert(cursor.clone());
        }
        Ok(())
    }

    fn remove(&mut self, path: &str, recursive: bool) -> std::result::Result<(), VfsError> {
        if path.ends_with("/.") {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "remove path must not end with `/.`",
            ));
        }
        let norm = Self::normalize_path(path)?;
        if norm == "/" {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "cannot remove root directory",
            ));
        }
        if let Some(removed) = self.files.remove(&norm) {
            self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            return Ok(());
        }
        if !self.dirs.contains(&norm) {
            return Err(VfsError::new(
                VfsErrorCode::NotFound,
                "filesystem entry not found",
            ));
        }
        let prefix = format!("{norm}/");
        let has_children = self.files.keys().any(|k| k.starts_with(&prefix))
            || self.dirs.iter().any(|d| d.starts_with(&prefix));
        if has_children && !recursive {
            return Err(VfsError::new(
                VfsErrorCode::DirectoryNotEmpty,
                "directory is not empty",
            ));
        }
        let child_files: Vec<String> = self
            .files
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for key in child_files {
            if let Some(removed) = self.files.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            }
        }
        let child_dirs: Vec<String> = self
            .dirs
            .iter()
            .filter(|d| d.starts_with(&prefix))
            .cloned()
            .collect();
        for dir in child_dirs {
            self.dirs.remove(&dir);
        }
        self.dirs.remove(&norm);
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> std::result::Result<(), VfsError> {
        let from_norm = Self::normalize_path(from)?;
        let to_norm = Self::normalize_path(to)?;
        if from_norm == "/" || to_norm == "/" {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "cannot rename root directory",
            ));
        }
        if from_norm == to_norm {
            if !self.files.contains_key(&from_norm) && !self.dirs.contains(&from_norm) {
                return Err(VfsError::new(
                    VfsErrorCode::NotFound,
                    "filesystem entry not found",
                ));
            }
            return Ok(());
        }

        if self.files.contains_key(&from_norm) {
            if self.dirs.contains(&to_norm) {
                return Err(VfsError::new(
                    VfsErrorCode::IsADirectory,
                    "destination path is a directory",
                ));
            }
            self.ensure_parent_dir(&to_norm)?;
            if let Some(old_dest) = self.files.remove(&to_norm) {
                self.total_bytes = self.total_bytes.saturating_sub(old_dest.len());
            }
            if let Some(bytes) = self.files.remove(&from_norm) {
                self.files.insert(to_norm, bytes);
            }
            return Ok(());
        }

        if self.dirs.contains(&from_norm) {
            let from_prefix = format!("{from_norm}/");
            if to_norm.starts_with(&from_prefix) {
                return Err(VfsError::new(
                    VfsErrorCode::InvalidArgument,
                    "cannot move directory into itself",
                ));
            }
            if self.files.contains_key(&to_norm) {
                return Err(VfsError::new(
                    VfsErrorCode::NotADirectory,
                    "destination path is a file, not a directory",
                ));
            }
            self.ensure_parent_dir(&to_norm)?;
            if self.dirs.contains(&to_norm) {
                let to_prefix = format!("{to_norm}/");
                let to_non_empty = self.files.keys().any(|k| k.starts_with(&to_prefix))
                    || self.dirs.iter().any(|d| d.starts_with(&to_prefix));
                if to_non_empty {
                    return Err(VfsError::new(
                        VfsErrorCode::DirectoryNotEmpty,
                        "destination directory is not empty",
                    ));
                }
            }
            let moved_files: Vec<(String, Vec<u8>)> = self
                .files
                .keys()
                .filter(|k| k.starts_with(&from_prefix))
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(|k| self.files.remove(&k).map(|v| (k, v)))
                .collect();
            for (old_path, bytes) in moved_files {
                let suffix = &old_path[from_norm.len()..];
                self.files.insert(format!("{to_norm}{suffix}"), bytes);
            }
            let moved_dirs: Vec<String> = self
                .dirs
                .iter()
                .filter(|d| *d == &from_norm || d.starts_with(&from_prefix))
                .cloned()
                .collect();
            for old_dir in moved_dirs {
                self.dirs.remove(&old_dir);
                let suffix = &old_dir[from_norm.len()..];
                self.dirs.insert(format!("{to_norm}{suffix}"));
            }
            return Ok(());
        }

        Err(VfsError::new(
            VfsErrorCode::NotFound,
            "filesystem entry not found",
        ))
    }

    fn copy_file(
        &mut self,
        from: &str,
        to: &str,
        overwrite: bool,
    ) -> std::result::Result<(), VfsError> {
        let from_norm = Self::normalize_path(from)?;
        let to_norm = Self::normalize_path(to)?;
        if self.dirs.contains(&from_norm) {
            return Err(VfsError::new(
                VfsErrorCode::IsADirectory,
                "source path is a directory",
            ));
        }
        let Some(bytes) = self.files.get(&from_norm).cloned() else {
            return Err(VfsError::new(
                VfsErrorCode::NotFound,
                "source file not found",
            ));
        };
        if from_norm == to_norm {
            if overwrite {
                return Ok(());
            }
            return Err(VfsError::new(
                VfsErrorCode::AlreadyExists,
                "destination file already exists",
            ));
        }
        self.write_file(&to_norm, &bytes, true, !overwrite, false)
    }
}

#[cfg(not(feature = "vael-fs"))]
fn get_vfs<'js>(ctx: &Ctx<'js>) -> JsResult<Rc<RefCell<VirtualFs>>> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.virtual_fs.clone().ok_or(rquickjs::Error::Unknown)
}

#[cfg(not(feature = "vael-fs"))]
fn throw_vfs_error<'js>(ctx: &Ctx<'js>, error: VfsError) -> rquickjs::Error {
    let raw_ctx = ctx.as_raw().as_ptr();
    let raw = unsafe { qjs::JS_NewError(raw_ctx) };
    if unsafe { qjs::JS_IsException(raw) } {
        return if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        };
    }
    let value = unsafe { Value::from_raw(ctx.clone(), raw) };
    let Some(object) = value.into_object() else {
        return rquickjs::Error::Unknown;
    };
    if let Some(proto) = ctx
        .userdata::<super::vael::VaelState>()
        .and_then(|s| s.virtual_fs_error_proto.clone())
        && let Ok(proto_obj) = proto.restore(ctx)
    {
        let rc = unsafe { qjs::JS_SetPrototype(raw_ctx, object.as_raw(), proto_obj.as_raw()) };
        if rc < 0 {
            return if ctx.has_exception() {
                rquickjs::Error::Exception
            } else {
                rquickjs::Error::Unknown
            };
        }
    }
    if let Err(err) = object.prop("name", Property::from("FsError").writable().configurable()) {
        return err;
    }
    if let Err(err) = object.prop(
        "message",
        Property::from(error.message.as_str())
            .writable()
            .configurable(),
    ) {
        return err;
    }
    if let Err(err) = object.prop(
        "code",
        Property::from(error.code.as_str())
            .writable()
            .enumerable()
            .configurable(),
    ) {
        return err;
    }
    ctx.throw(object.into_value())
}

#[cfg(not(feature = "vael-fs"))]
fn read_strict_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    surrogate_err: fn() -> VfsError,
) -> JsResult<String> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let js_str =
        JsString::from_value(value.clone()).map_err(|_| Exception::throw_type(ctx, type_msg))?;
    match js_str.to_string() {
        Ok(text) => Ok(text),
        Err(rquickjs::Error::FromJs { .. } | rquickjs::Error::Utf8(_)) => {
            Err(throw_vfs_error(ctx, surrogate_err()))
        }
        Err(other) => Err(other),
    }
}

#[cfg(not(feature = "vael-fs"))]
fn read_path<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> JsResult<String> {
    read_strict_string(ctx, value, type_msg, || {
        VfsError::new(
            VfsErrorCode::InvalidPath,
            "path contains an unpaired UTF-16 surrogate",
        )
    })
}

#[cfg(not(feature = "vael-fs"))]
fn read_text<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> JsResult<String> {
    read_strict_string(ctx, value, type_msg, || {
        VfsError::new(
            VfsErrorCode::InvalidUtf8,
            "text contains an unpaired UTF-16 surrogate",
        )
    })
}

#[cfg(not(feature = "vael-fs"))]
fn read_uint8_array<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> JsResult<Vec<u8>> {
    with_uint8_array_bytes(ctx, value, type_msg, |slice| Ok(slice.to_vec()))
}

#[cfg(not(feature = "vael-fs"))]
fn opt_bool<'js>(ctx: &Ctx<'js>, val: &Value<'js>, target: &mut bool, msg: &str) -> JsResult<()> {
    if val.is_undefined() {
        return Ok(());
    }
    let Some(b) = val.as_bool() else {
        return Err(Exception::throw_type(ctx, msg));
    };
    *target = b;
    Ok(())
}

#[cfg(not(feature = "vael-fs"))]
fn read_max_bytes<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> JsResult<Option<u64>> {
    let mut max_bytes = None;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "maxBytes" => {
                if val.is_undefined() {
                    return Ok(());
                }
                if !val.is_number() {
                    return Err(Exception::throw_type(
                        ctx,
                        "options.maxBytes must be a number",
                    ));
                }
                let Some(num) = val.as_number() else {
                    return Err(Exception::throw_type(
                        ctx,
                        "options.maxBytes must be a number",
                    ));
                };
                if !num.is_finite() || num.trunc() != num || num < 0.0 || num > MAX_SAFE_INTEGER_F64
                {
                    return Err(Exception::throw_range(
                        ctx,
                        "options.maxBytes must be a non-negative safe integer",
                    ));
                }
                max_bytes = Some(num as u64);
                Ok(())
            }
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;
    Ok(max_bytes)
}

#[cfg(not(feature = "vael-fs"))]
fn read_write_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
) -> JsResult<(bool, bool, bool)> {
    let mut create = true;
    let mut create_new = false;
    let mut append = false;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "create" => opt_bool(ctx, val, &mut create, "options.create must be a boolean"),
            "createNew" => opt_bool(
                ctx,
                val,
                &mut create_new,
                "options.createNew must be a boolean",
            ),
            "append" => opt_bool(ctx, val, &mut append, "options.append must be a boolean"),
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;
    Ok((create, create_new, append))
}

#[cfg(not(feature = "vael-fs"))]
fn read_atomic_options<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> JsResult<bool> {
    let mut sync = true;
    let mut overwrite = true;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "sync" => opt_bool(ctx, val, &mut sync, "options.sync must be a boolean"),
            "overwrite" => opt_bool(
                ctx,
                val,
                &mut overwrite,
                "options.overwrite must be a boolean",
            ),
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;
    Ok(overwrite)
}

#[cfg(not(feature = "vael-fs"))]
fn read_recursive_option<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> JsResult<bool> {
    let mut recursive = false;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "recursive" => opt_bool(
                ctx,
                val,
                &mut recursive,
                "options.recursive must be a boolean",
            ),
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;
    Ok(recursive)
}

#[cfg(not(feature = "vael-fs"))]
fn read_copy_options<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> JsResult<bool> {
    let mut overwrite = false;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "overwrite" => opt_bool(
                ctx,
                val,
                &mut overwrite,
                "options.overwrite must be a boolean",
            ),
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;
    Ok(overwrite)
}

#[cfg(not(feature = "vael-fs"))]
fn file_info_to_js<'js>(ctx: &Ctx<'js>, info: VfsFileInfo) -> JsResult<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    object.prop(
        "isFile",
        Property::from(info.is_file)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    object.prop(
        "isDirectory",
        Property::from(info.is_directory)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    object.prop(
        "isSymlink",
        Property::from(false).writable().enumerable().configurable(),
    )?;
    object.prop(
        "size",
        Property::from(info.size as f64)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    object.prop(
        "modifiedMs",
        Property::from(Value::new_null(ctx.clone()))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    object.prop(
        "readonly",
        Property::from(false).writable().enumerable().configurable(),
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

#[cfg(not(feature = "vael-fs"))]
fn dir_entries_to_js<'js>(ctx: &Ctx<'js>, entries: Vec<VfsDirEntry>) -> JsResult<Array<'js>> {
    let array = Array::new(ctx.clone())?;
    for (index, entry) in entries.into_iter().enumerate() {
        let item = Object::new(ctx.clone())?;
        item.prop(
            "name",
            Property::from(entry.name.as_str())
                .writable()
                .enumerable()
                .configurable(),
        )?;
        item.prop(
            "isFile",
            Property::from(entry.is_file)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        item.prop(
            "isDirectory",
            Property::from(entry.is_directory)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        item.prop(
            "isSymlink",
            Property::from(false).writable().enumerable().configurable(),
        )?;
        freeze_native(ctx, &item)?;
        array.as_object().prop(
            index as u32,
            Property::from(item).writable().enumerable().configurable(),
        )?;
    }
    Ok(array)
}

#[cfg(not(feature = "vael-fs"))]
fn read_file_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<TypedArray<'js, u8>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "readFile takes one or two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let max_bytes = read_max_bytes(&ctx, args.0.get(1))?;
    let vfs = get_vfs(&ctx)?;
    let bytes = vfs
        .borrow()
        .read_file(&path, max_bytes)
        .map_err(|e| throw_vfs_error(&ctx, e))?;
    TypedArray::<u8>::new(ctx, bytes)
}

#[cfg(not(feature = "vael-fs"))]
fn read_text_file_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<String> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "readTextFile takes one or two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let max_bytes = read_max_bytes(&ctx, args.0.get(1))?;
    let vfs = get_vfs(&ctx)?;
    let text = vfs
        .borrow()
        .read_text_file(&path, max_bytes)
        .map_err(|e| throw_vfs_error(&ctx, e))?;
    Ok(text)
}

#[cfg(not(feature = "vael-fs"))]
fn write_file_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "writeFile takes two or three arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let bytes = read_uint8_array(&ctx, &args.0[1], "data must be a Uint8Array")?;
    let (create, create_new, append) = read_write_options(&ctx, args.0.get(2))?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .write_file(&path, &bytes, create, create_new, append)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

#[cfg(not(feature = "vael-fs"))]
fn write_text_file_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "writeTextFile takes two or three arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let text = read_text(&ctx, &args.0[1], "text must be a string")?;
    let (create, create_new, append) = read_write_options(&ctx, args.0.get(2))?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .write_file(&path, text.as_bytes(), create, create_new, append)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

#[cfg(not(feature = "vael-fs"))]
fn write_file_atomic_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "writeFileAtomic takes two or three arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let bytes = if args.0[1].is_string() {
        read_text(&ctx, &args.0[1], "data must be a Uint8Array or string")?.into_bytes()
    } else {
        read_uint8_array(&ctx, &args.0[1], "data must be a Uint8Array or string")?
    };
    let overwrite = read_atomic_options(&ctx, args.0.get(2))?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .write_file_atomic(&path, &bytes, overwrite)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

#[cfg(not(feature = "vael-fs"))]
fn append_file_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "appendFile takes exactly two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let bytes = if args.0[1].is_string() {
        read_text(&ctx, &args.0[1], "data must be a Uint8Array or string")?.into_bytes()
    } else {
        read_uint8_array(&ctx, &args.0[1], "data must be a Uint8Array or string")?
    };
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .append_file(&path, &bytes)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

#[cfg(not(feature = "vael-fs"))]
fn exists_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<bool> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "exists takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let vfs = get_vfs(&ctx)?;
    let found = vfs
        .borrow()
        .exists(&path)
        .map_err(|e| throw_vfs_error(&ctx, e))?;
    Ok(found)
}

#[cfg(not(feature = "vael-fs"))]
fn stat_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "stat takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let vfs = get_vfs(&ctx)?;
    let info = vfs
        .borrow()
        .stat(&path)
        .map_err(|e| throw_vfs_error(&ctx, e))?;
    file_info_to_js(&ctx, info)
}

#[cfg(not(feature = "vael-fs"))]
fn read_dir_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<Array<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "readDir takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let vfs = get_vfs(&ctx)?;
    let entries = vfs
        .borrow()
        .read_dir(&path)
        .map_err(|e| throw_vfs_error(&ctx, e))?;
    dir_entries_to_js(&ctx, entries)
}

#[cfg(not(feature = "vael-fs"))]
fn mkdir_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "mkdir takes one or two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let recursive = read_recursive_option(&ctx, args.0.get(1))?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .mkdir(&path, recursive)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

#[cfg(not(feature = "vael-fs"))]
fn remove_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "remove takes one or two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let recursive = read_recursive_option(&ctx, args.0.get(1))?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .remove(&path, recursive)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

#[cfg(not(feature = "vael-fs"))]
fn rename_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "rename takes exactly two arguments",
        ));
    }
    let from = read_path(&ctx, &args.0[0], "from must be a string")?;
    let to = read_path(&ctx, &args.0[1], "to must be a string")?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .rename(&from, &to)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

#[cfg(not(feature = "vael-fs"))]
fn copy_file_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "copyFile takes two or three arguments",
        ));
    }
    let from = read_path(&ctx, &args.0[0], "from must be a string")?;
    let to = read_path(&ctx, &args.0[1], "to must be a string")?;
    let overwrite = read_copy_options(&ctx, args.0.get(2))?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .copy_file(&from, &to, overwrite)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

#[cfg(not(feature = "vael-fs"))]
fn cwd_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<String> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "cwd takes no arguments"));
    }
    Ok("/".to_owned())
}

/// Builds the frozen virtual `vael:fs` registry object and `FsError.prototype`.
#[cfg(not(feature = "vael-fs"))]
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> JsResult<(Object<'js>, Object<'js>)> {
    let fs_error_ctor: Function<'js> = ctx.eval(
        r#"(function () {
            class FsError extends Error {
                constructor(message, code) {
                    super(message);
                    this.name = "FsError";
                    if (code !== undefined) this.code = code;
                }
            }
            return FsError;
        })()"#,
    )?;
    let fs_error_proto: Object<'js> = fs_error_ctor.get("prototype")?;
    freeze_native(ctx, &fs_error_proto)?;
    if let Some(ctor_obj) = fs_error_ctor.as_object() {
        freeze_native(ctx, ctor_obj)?;
    }

    let object = Object::new(ctx.clone())?;
    object.set("FsError", fs_error_ctor)?;
    object.set(
        "readFile",
        Function::new(ctx.clone(), read_file_js)?
            .with_name("readFile")?
            .with_length(2)?,
    )?;
    object.set(
        "readTextFile",
        Function::new(ctx.clone(), read_text_file_js)?
            .with_name("readTextFile")?
            .with_length(2)?,
    )?;
    object.set(
        "writeFile",
        Function::new(ctx.clone(), write_file_js)?
            .with_name("writeFile")?
            .with_length(3)?,
    )?;
    object.set(
        "writeTextFile",
        Function::new(ctx.clone(), write_text_file_js)?
            .with_name("writeTextFile")?
            .with_length(3)?,
    )?;
    object.set(
        "writeFileAtomic",
        Function::new(ctx.clone(), write_file_atomic_js)?
            .with_name("writeFileAtomic")?
            .with_length(3)?,
    )?;
    object.set(
        "appendFile",
        Function::new(ctx.clone(), append_file_js)?
            .with_name("appendFile")?
            .with_length(2)?,
    )?;
    object.set(
        "exists",
        Function::new(ctx.clone(), exists_js)?
            .with_name("exists")?
            .with_length(1)?,
    )?;
    object.set(
        "stat",
        Function::new(ctx.clone(), stat_js)?
            .with_name("stat")?
            .with_length(1)?,
    )?;
    object.set(
        "readDir",
        Function::new(ctx.clone(), read_dir_js)?
            .with_name("readDir")?
            .with_length(1)?,
    )?;
    object.set(
        "mkdir",
        Function::new(ctx.clone(), mkdir_js)?
            .with_name("mkdir")?
            .with_length(2)?,
    )?;
    object.set(
        "remove",
        Function::new(ctx.clone(), remove_js)?
            .with_name("remove")?
            .with_length(2)?,
    )?;
    object.set(
        "rename",
        Function::new(ctx.clone(), rename_js)?
            .with_name("rename")?
            .with_length(2)?,
    )?;
    object.set(
        "copyFile",
        Function::new(ctx.clone(), copy_file_js)?
            .with_name("copyFile")?
            .with_length(3)?,
    )?;
    object.set(
        "cwd",
        Function::new(ctx.clone(), cwd_js)?
            .with_name("cwd")?
            .with_length(0)?,
    )?;
    freeze_native(ctx, &object)?;
    Ok((object, fs_error_proto))
}

/// The native QuickJS module served for virtual `vael:fs`.
#[cfg(not(feature = "vael-fs"))]
pub(super) struct VirtualFsModule;

#[cfg(not(feature = "vael-fs"))]
impl ModuleDef for VirtualFsModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> JsResult<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> JsResult<()> {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(fs) = state.virtual_fs_obj.as_ref() else {
            return Err(rquickjs::Error::Unknown);
        };
        let object = fs.clone().restore(ctx)?;
        for name in EXPORTS {
            let value: Value<'js> = object.get(*name)?;
            exports.export(*name, value)?;
        }
        Ok(())
    }
}
