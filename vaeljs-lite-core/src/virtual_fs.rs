//! Bounded in-memory virtual filesystem (`virtual-fs` feature) and safe
//! synchronous `vael:fs` virtual module surface matching `vaeljs-std (fs)`.
//!
//! All paths are POSIX paths rooted at `/`. Empty paths, NUL bytes, and `..`
//! traversal segments are rejected cleanly. Quotas enforce at most
//! [`MAX_VFS_FILES`] files, [`MAX_VFS_DIRS`] directories,
//! [`MAX_VFS_PATH_BYTES`] bytes per path, [`MAX_VFS_DEPTH`] path components,
//! [`MAX_VFS_FILE_BYTES`] bytes per file, and [`MAX_VFS_TOTAL_BYTES`] total
//! bytes across all files and directory entries.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::rc::Rc;

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result as JsResult, String as JsString, TypedArray,
    Value, function::Rest, module::ModuleDef, object::Property,
};

use crate::native::{freeze_native, parse_options, throw_coded_error, with_uint8_array_bytes};

/// Canonical `vael:fs` module specifier served when `virtual-fs` is active.
pub(super) const SPECIFIER: &str = "vael:fs";

/// Exact named exports of `vael:fs`, matching `vaeljs-std (fs)::EXPORTS`.
pub(super) const EXPORTS: &[&str] = &[
    "readFile",
    "readTextFile",
    "writeFile",
    "writeTextFile",
    "writeFileAtomic",
    "exists",
    "stat",
    "lstat",
    "readDir",
    "mkdir",
    "remove",
    "rename",
    "copyFile",
    "realpath",
];

/// Maximum number of regular files permitted in a [`VirtualFs`].
pub(crate) const MAX_VFS_FILES: usize = 128;
/// Maximum number of directories (including `/`) permitted in a [`VirtualFs`].
pub(crate) const MAX_VFS_DIRS: usize = 128;
/// Maximum normalized path length in bytes permitted in a [`VirtualFs`].
pub(crate) const MAX_VFS_PATH_BYTES: usize = 1024;
/// Maximum directory nesting depth permitted in a [`VirtualFs`].
pub(crate) const MAX_VFS_DEPTH: usize = 32;
/// Maximum byte length permitted for a single file in a [`VirtualFs`].
pub(crate) const MAX_VFS_FILE_BYTES: usize = 1024 * 1024;
/// Maximum combined byte length permitted across all files and directories.
pub(crate) const MAX_VFS_TOTAL_BYTES: usize = 4 * 1024 * 1024;

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Stable machine-readable error codes matching `vaeljs-std (fs)::FsErrorCode`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

#[derive(Clone, Copy, Debug)]
struct VfsFileInfo {
    is_file: bool,
    is_directory: bool,
    size: u64,
}

#[derive(Clone, Debug)]
struct VfsDirEntry {
    name: String,
    is_file: bool,
    is_directory: bool,
}

fn has_trailing_dot_segment(raw: &str) -> bool {
    let mut bytes = raw.as_bytes();
    while bytes.len() > 1 && bytes[bytes.len() - 1] == b'/' {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes == b"." || bytes.ends_with(b"/.")
}

fn has_trailing_slash(raw: &str) -> bool {
    raw.len() > 1 && raw.ends_with('/')
}

fn reject_file_target_syntax(raw: &str) -> std::result::Result<(), VfsError> {
    if has_trailing_slash(raw) || has_trailing_dot_segment(raw) {
        return Err(VfsError::new(
            VfsErrorCode::InvalidPath,
            "file target path must not end with `/` or `.`",
        ));
    }
    Ok(())
}

fn validate_vfs_path_bounds(path: &str) -> std::result::Result<(), VfsError> {
    if path.len() > MAX_VFS_PATH_BYTES {
        return Err(VfsError::new(
            VfsErrorCode::InvalidPath,
            format!("path exceeds maximum length of {MAX_VFS_PATH_BYTES} bytes"),
        ));
    }
    let depth = if path == "/" {
        0
    } else {
        path[1..].split('/').count()
    };
    if depth > MAX_VFS_DEPTH {
        return Err(VfsError::new(
            VfsErrorCode::InvalidPath,
            format!("path exceeds maximum depth of {MAX_VFS_DEPTH}"),
        ));
    }
    Ok(())
}

/// Bounded in-memory POSIX filesystem rooted at `/`.
#[derive(Clone, Debug)]
pub(crate) struct VirtualFs {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    total_bytes: usize,
}

impl VirtualFs {
    /// Normalizes a POSIX virtual path rooted at `/`, collapsing redundant `/`
    /// and `.` segments and rejecting empty paths, NUL bytes, `..` traversal
    /// segments, paths exceeding [`MAX_VFS_PATH_BYTES`], and depths exceeding
    /// [`MAX_VFS_DEPTH`].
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
                other => {
                    if segments.len() >= MAX_VFS_DEPTH {
                        return Err(VfsError::new(
                            VfsErrorCode::InvalidPath,
                            format!("path exceeds maximum depth of {MAX_VFS_DEPTH}"),
                        ));
                    }
                    segments.push(other);
                }
            }
        }
        let norm = if segments.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", segments.join("/"))
        };
        if norm.len() > MAX_VFS_PATH_BYTES {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                format!("path exceeds maximum length of {MAX_VFS_PATH_BYTES} bytes"),
            ));
        }
        Ok(norm)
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
            return Err("resolved module path cannot be root directory `/`".to_owned());
        }
        if segments.len() > MAX_VFS_DEPTH {
            return Err(format!(
                "resolved module path exceeds maximum depth of {MAX_VFS_DEPTH}"
            ));
        }
        let resolved = format!("/{}", segments.join("/"));
        if resolved.len() > MAX_VFS_PATH_BYTES {
            return Err(format!(
                "resolved module path exceeds maximum length of {MAX_VFS_PATH_BYTES} bytes"
            ));
        }
        Ok(resolved)
    }

    fn insert_dir_checked(&mut self, dir: String) -> std::result::Result<(), VfsError> {
        if self.dirs.contains(&dir) {
            return Ok(());
        }
        if self.dirs.len() >= MAX_VFS_DIRS {
            return Err(VfsError::new(
                VfsErrorCode::TooLarge,
                format!("virtual filesystem exceeds maximum of {MAX_VFS_DIRS} directories"),
            ));
        }
        let next_total = self.total_bytes.checked_add(dir.len()).ok_or_else(|| {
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
        self.dirs.insert(dir);
        Ok(())
    }

    /// Builds a bounded [`VirtualFs`] from an initial map of files.
    pub(crate) fn new(initial: BTreeMap<String, Vec<u8>>) -> std::result::Result<Self, VfsError> {
        let mut dirs = BTreeSet::new();
        dirs.insert("/".to_owned());
        let mut vfs = Self {
            files: BTreeMap::new(),
            dirs,
            total_bytes: 1,
        };

        for (raw_path, bytes) in initial {
            reject_file_target_syntax(&raw_path)?;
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
            if vfs.dirs.contains(&norm) {
                return Err(VfsError::new(
                    VfsErrorCode::IsADirectory,
                    "virtual file path conflicts with directory",
                ));
            }
            let existing_len = vfs.files.get(&norm).map_or(0, Vec::len);
            if !vfs.files.contains_key(&norm) && vfs.files.len() >= MAX_VFS_FILES {
                return Err(VfsError::new(
                    VfsErrorCode::TooLarge,
                    format!("virtual filesystem exceeds maximum of {MAX_VFS_FILES} files"),
                ));
            }

            // Ensure all ancestor directories exist and do not collide with files.
            let mut cursor = String::new();
            let parts: Vec<&str> = norm[1..].split('/').collect();
            for part in &parts[..parts.len().saturating_sub(1)] {
                cursor.push('/');
                cursor.push_str(part);
                if vfs.files.contains_key(&cursor) {
                    return Err(VfsError::new(
                        VfsErrorCode::NotADirectory,
                        "path component is a file, not a directory",
                    ));
                }
                vfs.insert_dir_checked(cursor.clone())?;
            }

            let next_total = vfs
                .total_bytes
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

            vfs.total_bytes = next_total;
            vfs.files.insert(norm, bytes);
        }

        Ok(vfs)
    }

    /// Returns whether a regular file exists at the given path.
    pub(crate) fn exists_file(&self, path: &str) -> bool {
        if reject_file_target_syntax(path).is_err() {
            return false;
        }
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
        reject_file_target_syntax(path)?;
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
        reject_file_target_syntax(path)?;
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
        reject_file_target_syntax(path)?;
        self.write_file(path, bytes, true, !overwrite, false)
    }

    fn exists(&self, path: &str) -> std::result::Result<bool, VfsError> {
        let norm = Self::normalize_path(path)?;
        if (has_trailing_slash(path) || has_trailing_dot_segment(path))
            && self.files.contains_key(&norm)
        {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "file target path must not end with `/` or `.`",
            ));
        }
        Ok(self.files.contains_key(&norm) || self.dirs.contains(&norm))
    }

    fn stat(&self, path: &str, no_follow: bool) -> std::result::Result<VfsFileInfo, VfsError> {
        if no_follow && has_trailing_dot_segment(path) {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "path must not end with a trailing '.' segment",
            ));
        }
        let norm = Self::normalize_path(path)?;
        if self.dirs.contains(&norm) {
            return Ok(VfsFileInfo {
                is_file: false,
                is_directory: true,
                size: 0,
            });
        }
        if let Some(bytes) = self.files.get(&norm) {
            if has_trailing_slash(path) || has_trailing_dot_segment(path) {
                return Err(VfsError::new(
                    VfsErrorCode::InvalidPath,
                    "file target path must not end with `/` or `.`",
                ));
            }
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

    fn realpath(&self, path: &str) -> std::result::Result<String, VfsError> {
        let norm = Self::normalize_path(path)?;
        if self.dirs.contains(&norm) {
            return Ok(norm);
        }
        if self.files.contains_key(&norm) {
            reject_file_target_syntax(path)?;
            return Ok(norm);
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
            return self.insert_dir_checked(norm);
        }
        let mut cursor = String::new();
        let mut to_insert = Vec::new();
        for part in norm[1..].split('/') {
            cursor.push('/');
            cursor.push_str(part);
            if self.files.contains_key(&cursor) {
                return Err(VfsError::new(
                    VfsErrorCode::NotADirectory,
                    "path component is not a directory",
                ));
            }
            if !self.dirs.contains(&cursor) {
                to_insert.push(cursor.clone());
            }
        }
        let new_dirs_count = self
            .dirs
            .len()
            .checked_add(to_insert.len())
            .ok_or_else(|| VfsError::new(VfsErrorCode::TooLarge, "directory count overflow"))?;
        if new_dirs_count > MAX_VFS_DIRS {
            return Err(VfsError::new(
                VfsErrorCode::TooLarge,
                format!("virtual filesystem exceeds maximum of {MAX_VFS_DIRS} directories"),
            ));
        }
        let added_bytes: usize = to_insert.iter().map(String::len).sum();
        let next_total = self.total_bytes.checked_add(added_bytes).ok_or_else(|| {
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
        for dir in to_insert {
            self.dirs.insert(dir);
        }
        Ok(())
    }

    fn remove(&mut self, path: &str, recursive: bool) -> std::result::Result<(), VfsError> {
        if has_trailing_dot_segment(path) {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "path must not end with a trailing '.' segment",
            ));
        }
        let norm = Self::normalize_path(path)?;
        if norm == "/" {
            return Err(VfsError::new(
                VfsErrorCode::InvalidPath,
                "cannot remove root directory",
            ));
        }
        if self.files.contains_key(&norm) {
            if has_trailing_slash(path) {
                return Err(VfsError::new(
                    VfsErrorCode::InvalidPath,
                    "file target path must not end with `/`",
                ));
            }
            if let Some(removed) = self.files.remove(&norm) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            }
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
            if self.dirs.remove(&dir) {
                self.total_bytes = self.total_bytes.saturating_sub(dir.len());
            }
        }
        if self.dirs.remove(&norm) {
            self.total_bytes = self.total_bytes.saturating_sub(norm.len());
        }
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
            if self.files.contains_key(&from_norm) {
                reject_file_target_syntax(from)?;
                reject_file_target_syntax(to)?;
                return Ok(());
            }
            if self.dirs.contains(&from_norm) {
                return Ok(());
            }
            return Err(VfsError::new(
                VfsErrorCode::NotFound,
                "filesystem entry not found",
            ));
        }

        if self.files.contains_key(&from_norm) {
            reject_file_target_syntax(from)?;
            reject_file_target_syntax(to)?;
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
            let moved_dirs: Vec<String> = self
                .dirs
                .iter()
                .filter(|d| *d == &from_norm || d.starts_with(&from_prefix))
                .cloned()
                .collect();
            let mut new_dirs = Vec::with_capacity(moved_dirs.len());
            let mut old_dir_bytes = 0usize;
            let mut new_dir_bytes = 0usize;
            for old_dir in &moved_dirs {
                let suffix = &old_dir[from_norm.len()..];
                let dest_dir = format!("{to_norm}{suffix}");
                validate_vfs_path_bounds(&dest_dir)?;
                old_dir_bytes = old_dir_bytes.saturating_add(old_dir.len());
                if !self.dirs.contains(&dest_dir) {
                    new_dir_bytes = new_dir_bytes.saturating_add(dest_dir.len());
                }
                new_dirs.push(dest_dir);
            }
            let moved_file_paths: Vec<(String, String)> = self
                .files
                .keys()
                .filter(|k| k.starts_with(&from_prefix))
                .map(|old_path| {
                    let suffix = &old_path[from_norm.len()..];
                    (old_path.clone(), format!("{to_norm}{suffix}"))
                })
                .collect();
            for (_, dest_file) in &moved_file_paths {
                validate_vfs_path_bounds(dest_file)?;
            }
            let next_total = self
                .total_bytes
                .saturating_sub(old_dir_bytes)
                .checked_add(new_dir_bytes)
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
            for (old_path, dest_file) in moved_file_paths {
                if let Some(bytes) = self.files.remove(&old_path) {
                    self.files.insert(dest_file, bytes);
                }
            }
            for old_dir in moved_dirs {
                self.dirs.remove(&old_dir);
            }
            for dest_dir in new_dirs {
                self.dirs.insert(dest_dir);
            }
            self.total_bytes = next_total;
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
        reject_file_target_syntax(from)?;
        reject_file_target_syntax(to)?;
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

fn get_vfs<'js>(ctx: &Ctx<'js>) -> JsResult<Rc<RefCell<VirtualFs>>> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.virtual_fs.clone().ok_or(rquickjs::Error::Unknown)
}

fn throw_vfs_error<'js>(ctx: &Ctx<'js>, error: VfsError) -> rquickjs::Error {
    throw_coded_error(ctx, None, error.code.as_str(), &error.message)
}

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

fn read_path<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> JsResult<String> {
    read_strict_string(ctx, value, type_msg, || {
        VfsError::new(
            VfsErrorCode::InvalidPath,
            "path contains an unpaired UTF-16 surrogate",
        )
    })
}

fn read_text<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> JsResult<String> {
    read_strict_string(ctx, value, type_msg, || {
        VfsError::new(
            VfsErrorCode::InvalidUtf8,
            "text contains an unpaired UTF-16 surrogate",
        )
    })
}

fn read_uint8_array<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> JsResult<Vec<u8>> {
    with_uint8_array_bytes(ctx, value, type_msg, |slice| {
        if slice.len() > MAX_VFS_FILE_BYTES {
            return Err(throw_vfs_error(
                ctx,
                VfsError::new(
                    VfsErrorCode::TooLarge,
                    format!("virtual file exceeds maximum size of {MAX_VFS_FILE_BYTES} bytes"),
                ),
            ));
        }
        Ok(slice.to_vec())
    })
}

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

fn write_text_file_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "writeTextFile takes two or three arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let text = read_text(&ctx, &args.0[1], "text must be a string")?;
    if text.len() > MAX_VFS_FILE_BYTES {
        return Err(throw_vfs_error(
            &ctx,
            VfsError::new(
                VfsErrorCode::TooLarge,
                format!("virtual file exceeds maximum size of {MAX_VFS_FILE_BYTES} bytes"),
            ),
        ));
    }
    let (create, create_new, append) = read_write_options(&ctx, args.0.get(2))?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .write_file(&path, text.as_bytes(), create, create_new, append)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

fn write_file_atomic_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "writeFileAtomic takes two or three arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let bytes = if args.0[1].is_string() {
        let text = read_text(&ctx, &args.0[1], "data must be a Uint8Array or string")?;
        if text.len() > MAX_VFS_FILE_BYTES {
            return Err(throw_vfs_error(
                &ctx,
                VfsError::new(
                    VfsErrorCode::TooLarge,
                    format!("virtual file exceeds maximum size of {MAX_VFS_FILE_BYTES} bytes"),
                ),
            ));
        }
        text.into_bytes()
    } else {
        read_uint8_array(&ctx, &args.0[1], "data must be a Uint8Array or string")?
    };
    let overwrite = read_atomic_options(&ctx, args.0.get(2))?;
    let vfs = get_vfs(&ctx)?;
    vfs.borrow_mut()
        .write_file_atomic(&path, &bytes, overwrite)
        .map_err(|e| throw_vfs_error(&ctx, e))
}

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
        .stat(&path, false)
        .map_err(|e| throw_vfs_error(&ctx, e))?;
    file_info_to_js(&ctx, info)
}

fn lstat_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "lstat takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let vfs = get_vfs(&ctx)?;
    let info = vfs
        .borrow()
        .stat(&path, true)
        .map_err(|e| throw_vfs_error(&ctx, e))?;
    file_info_to_js(&ctx, info)
}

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

fn realpath_js<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> JsResult<String> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "realpath takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let vfs = get_vfs(&ctx)?;
    let resolved = vfs
        .borrow()
        .realpath(&path)
        .map_err(|e| throw_vfs_error(&ctx, e))?;
    Ok(resolved)
}

/// Builds the frozen virtual `vael:fs` registry object matching
/// `vaeljs-std (fs)::EXPORTS`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> JsResult<Object<'js>> {
    let object = Object::new(ctx.clone())?;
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
        "lstat",
        Function::new(ctx.clone(), lstat_js)?
            .with_name("lstat")?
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
        "realpath",
        Function::new(ctx.clone(), realpath_js)?
            .with_name("realpath")?
            .with_length(1)?,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// The native QuickJS module served for virtual `vael:fs`.
pub(super) struct VirtualFsModule;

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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{MAX_VFS_DEPTH, MAX_VFS_PATH_BYTES, VirtualFs};

    #[test]
    fn normalize_path_rejects_excessive_depth_early() {
        let deep = "/a".repeat(2_000);
        let err = VirtualFs::normalize_path(&deep).unwrap_err();
        assert!(err.message.contains("maximum depth"));
    }

    #[test]
    fn rename_validates_moved_files_path_length_before_mutating() {
        let mut initial = BTreeMap::new();
        let file_name = "f".repeat(100);
        let old_file = format!("/src/{file_name}");
        initial.insert(old_file.clone(), b"payload".to_vec());
        let mut vfs = VirtualFs::new(initial).unwrap();

        let dest_prefix = format!("/{}", "d".repeat(MAX_VFS_PATH_BYTES - 50));
        assert!(dest_prefix.len() <= MAX_VFS_PATH_BYTES);
        let err = vfs.rename("/src", &dest_prefix).unwrap_err();
        assert!(
            err.message.contains("maximum length"),
            "got: {}",
            err.message
        );

        // Atomicity: original directory and file must remain intact.
        assert!(vfs.exists("/src").unwrap());
        assert_eq!(vfs.read_file(&old_file, None).unwrap(), b"payload");
        assert!(!vfs.exists(&dest_prefix).unwrap());
    }

    #[test]
    fn rename_validates_moved_files_depth_before_mutating() {
        let mut initial = BTreeMap::new();
        initial.insert("/src/sub/file.txt".to_owned(), b"data".to_vec());
        let mut vfs = VirtualFs::new(initial).unwrap();

        // Destination directory is within MAX_VFS_DEPTH (MAX_VFS_DEPTH - 1),
        // while the child directory+file pushes the moved file to MAX_VFS_DEPTH + 1.
        let deep_dest = "/d".repeat(MAX_VFS_DEPTH - 1);
        vfs.mkdir(&deep_dest[..deep_dest.rfind('/').unwrap()], true)
            .unwrap();
        let err = vfs.rename("/src", &deep_dest).unwrap_err();
        assert!(
            err.message.contains("maximum depth"),
            "got: {}",
            err.message
        );

        // Atomicity: original directory and file must remain intact.
        assert!(vfs.exists("/src/sub").unwrap());
        assert_eq!(vfs.read_file("/src/sub/file.txt", None).unwrap(), b"data");
    }
}
