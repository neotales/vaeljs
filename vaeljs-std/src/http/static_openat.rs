//! Anchored, symlink-refusing static file root and component walk.
//!
//! A [`StaticRoot`] pins the configured root once at registration time. Every
//! request then walks validated, single-component relative segments directly
//! beneath that root without re-canonicalizing the root pathname, rejects
//! dotfiles unless explicitly enabled, refuses symbolic links/reparse points at
//! every component, and opens the final regular file with `O_NONBLOCK` before
//! checking its file type so FIFOs cannot block the server.

use std::fs::File;
#[cfg(not(any(unix, windows)))]
use std::fs::{Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(unix)]
use std::os::fd::{AsFd, OwnedFd};

#[cfg(unix)]
use rustix::fs::{CWD, Mode, OFlags, openat};

use crate::http::static_files::mime_type_for_path;

/// Opened static file returned by [`StaticRoot::open_file`].
#[derive(Debug)]
pub struct OpenedStaticFile {
    /// Open, regular-file descriptor positioned at offset zero.
    pub file: File,
    /// Exact file length reported by `fstat` on the opened descriptor.
    pub size: u64,
    /// MIME type inferred from the resolved file name.
    pub mime_type: &'static str,
    /// Optional last-modification timestamp from the opened file metadata.
    pub modified: Option<SystemTime>,
}

/// Anchored root directory for safe static file serving.
#[derive(Debug)]
pub struct StaticRoot {
    #[cfg(unix)]
    root_fd: OwnedFd,
    #[cfg(not(any(unix, windows)))]
    root_path: PathBuf,
    #[cfg(windows)]
    root_handle: File,
    canonical_path: PathBuf,
}

impl StaticRoot {
    /// Opens and pins `root` as an anchored directory root.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` when the path does not exist, `InvalidInput` when it
    /// is not a directory or contains a NUL byte, or another OS error when the
    /// directory cannot be opened.
    pub fn open(root: &Path) -> io::Result<Self> {
        let Some(root_str) = root.to_str() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "static root is not a valid UTF-8 path",
            ));
        };
        if root_str.is_empty() || root_str.as_bytes().contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "static root path is invalid",
            ));
        }
        let canonical = std::fs::canonicalize(root)?;
        if !canonical.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "static root is not a directory",
            ));
        }

        #[cfg(unix)]
        {
            let Some(canonical_str) = canonical.to_str() else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "static root is not a valid UTF-8 path",
                ));
            };
            let fd = openat(
                CWD,
                canonical_str,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|err| io::Error::from_raw_os_error(err.raw_os_error()))?;
            Ok(Self {
                root_fd: fd,
                canonical_path: canonical,
            })
        }
        #[cfg(windows)]
        {
            // Pin the root handle once; every component below is opened
            // relative to it with NtCreateFile (see `open_file_windows`).
            let handle = crate::http_static_openat_windows::open_root_handle(&canonical)?;
            Ok(Self {
                root_handle: handle,
                canonical_path: canonical,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(Self {
                root_path: canonical.clone(),
                canonical_path: canonical,
            })
        }
    }

    /// Returns the canonical root path captured at registration time.
    #[must_use]
    pub fn canonical_path(&self) -> &Path {
        &self.canonical_path
    }

    /// Resolves and opens `relative_path` beneath the anchored root.
    ///
    /// `relative_path` is an already percent-decoded URL path capture. Every
    /// component is validated as a single UTF-8 path component; `.`, `..`,
    /// separators, NUL/control characters, drive prefixes, and dotfile
    /// components (unless `allow_dotfiles`) are rejected. Every component is
    /// opened without following symlinks/reparse points.
    ///
    /// # Errors
    ///
    /// Returns `InvalidInput` for traversal or symlink/reparse components,
    /// `NotFound` when the target or directory index does not exist or is not
    /// a regular file, `InvalidData` when the file exceeds `max_bytes`, and
    /// other OS errors as appropriate.
    pub fn open_file(
        &self,
        relative_path: &str,
        index_file: Option<&str>,
        allow_dotfiles: bool,
        max_bytes: u64,
    ) -> io::Result<OpenedStaticFile> {
        let (components, requires_dir) = parse_relative_path(relative_path, allow_dotfiles)?;
        if let Some(index) = index_file {
            validate_component(index, allow_dotfiles)?;
        }
        #[cfg(unix)]
        {
            self.open_file_unix(&components, requires_dir, index_file, max_bytes)
        }
        #[cfg(windows)]
        {
            self.open_file_windows(
                &components,
                requires_dir,
                index_file,
                allow_dotfiles,
                max_bytes,
            )
        }
        #[cfg(not(any(unix, windows)))]
        {
            self.open_file_portable(&components, requires_dir, index_file, max_bytes)
        }
    }

    #[cfg(unix)]
    fn open_file_unix(
        &self,
        components: &[String],
        requires_dir: bool,
        index_file: Option<&str>,
        max_bytes: u64,
    ) -> io::Result<OpenedStaticFile> {
        if components.is_empty() {
            let index = index_file.ok_or_else(not_found)?;
            let fd = open_entry(self.root_fd.as_fd(), index, false)?;
            let file = File::from(fd);
            return finish_regular_file(file, index, max_bytes);
        }

        let last = components.len() - 1;
        let mut owned_dir: Option<OwnedFd> = None;
        for component in &components[..last] {
            let next = {
                let parent = owned_dir
                    .as_ref()
                    .map_or_else(|| self.root_fd.as_fd(), AsFd::as_fd);
                open_entry(parent, component, true)?
            };
            owned_dir = Some(next);
        }

        let parent_fd = owned_dir
            .as_ref()
            .map_or_else(|| self.root_fd.as_fd(), AsFd::as_fd);
        let final_name = &components[last];
        let final_fd = open_entry(parent_fd, final_name, false)?;
        let final_file = File::from(final_fd);
        let final_meta = final_file.metadata()?;

        if final_meta.is_dir() {
            let index = index_file.ok_or_else(not_found)?;
            let index_fd = open_entry(final_file.as_fd(), index, false)?;
            let index_file = File::from(index_fd);
            return finish_regular_file(index_file, index, max_bytes);
        }
        if requires_dir || !final_meta.is_file() {
            return Err(not_found());
        }
        finish_regular_file(final_file, final_name, max_bytes)
    }

    #[cfg(windows)]
    fn open_file_windows(
        &self,
        components: &[String],
        requires_dir: bool,
        index_file: Option<&str>,
        allow_dotfiles: bool,
        max_bytes: u64,
    ) -> io::Result<OpenedStaticFile> {
        use crate::http_static_openat_windows::{
            OpenedComponent, open_child_dir, open_child_file, open_component,
        };

        if components.is_empty() {
            let index = index_file.ok_or_else(not_found)?;
            let file = open_child_file(&self.root_handle, index, allow_dotfiles)?;
            return finish_regular_file(file, index, max_bytes);
        }

        let last = components.len() - 1;
        let mut owned_dir: Option<File> = None;
        for component in &components[..last] {
            let parent = owned_dir.as_ref().unwrap_or(&self.root_handle);
            owned_dir = Some(open_child_dir(parent, component, allow_dotfiles)?);
        }

        let parent = owned_dir.as_ref().unwrap_or(&self.root_handle);
        let final_name = &components[last];
        match open_component(parent, final_name, allow_dotfiles)? {
            OpenedComponent::File(final_file) => {
                if requires_dir {
                    return Err(not_found());
                }
                finish_regular_file(final_file, final_name, max_bytes)
            }
            OpenedComponent::Directory(dir_file) => {
                let index = index_file.ok_or_else(not_found)?;
                let index_file_handle = open_child_file(&dir_file, index, allow_dotfiles)?;
                finish_regular_file(index_file_handle, index, max_bytes)
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn open_file_portable(
        &self,
        components: &[String],
        requires_dir: bool,
        index_file: Option<&str>,
        max_bytes: u64,
    ) -> io::Result<OpenedStaticFile> {
        if components.is_empty() {
            let index = index_file.ok_or_else(not_found)?;
            let file = open_portable(&self.root_path, index)?;
            return finish_regular_file(file, index, max_bytes);
        }

        let mut current = self.root_path.clone();
        let last = components.len() - 1;
        for component in &components[..last] {
            current.push(component);
            let meta = std::fs::symlink_metadata(&current)?;
            if is_reparse_or_symlink(&meta) || !meta.is_dir() {
                return Err(invalid_component());
            }
        }

        let final_name = &components[last];
        let final_path = current.join(final_name);
        let final_meta = std::fs::symlink_metadata(&final_path)?;
        if is_reparse_or_symlink(&final_meta) {
            return Err(invalid_component());
        }
        let final_file = open_portable(&current, final_name)?;
        let opened_meta = final_file.metadata()?;
        if is_reparse_or_symlink(&opened_meta) {
            return Err(invalid_component());
        }

        if opened_meta.is_dir() {
            let index = index_file.ok_or_else(not_found)?;
            let index_file = open_portable(&current.join(final_name), index)?;
            return finish_regular_file(index_file, index, max_bytes);
        }
        if requires_dir || !opened_meta.is_file() {
            return Err(not_found());
        }
        finish_regular_file(final_file, final_name, max_bytes)
    }
}

fn not_found() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "static file not found")
}

fn invalid_component() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "static path component is invalid or is a symlink",
    )
}

fn parse_relative_path(
    relative_path: &str,
    allow_dotfiles: bool,
) -> io::Result<(Vec<String>, bool)> {
    if relative_path.bytes().any(|b| b < 0x20 || b == 0x7F)
        || relative_path.contains('\\')
        || relative_path.contains(':')
    {
        return Err(invalid_component());
    }
    let requires_dir = relative_path.ends_with('/');
    let trimmed = relative_path.strip_suffix('/').unwrap_or(relative_path);
    let mut components = Vec::new();
    if !trimmed.is_empty() {
        for raw in trimmed.split('/') {
            validate_component(raw, allow_dotfiles)?;
            components.push(raw.to_owned());
        }
    } else if !relative_path.is_empty() && relative_path != "/" {
        return Err(invalid_component());
    }
    Ok((components, requires_dir))
}

fn validate_component(component: &str, allow_dotfiles: bool) -> io::Result<()> {
    if component.is_empty()
        || component == "."
        || component == ".."
        || component.contains('/')
        || component.contains('\\')
        || component.contains(':')
        || component.contains('\0')
        || component.bytes().any(|b| b < 0x20 || b == 0x7F)
    {
        return Err(invalid_component());
    }
    if !allow_dotfiles && component.starts_with('.') {
        return Err(invalid_component());
    }
    Ok(())
}

fn finish_regular_file(file: File, name: &str, max_bytes: u64) -> io::Result<OpenedStaticFile> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_found());
    }
    let size = meta.len();
    if size > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "static file exceeds size limit",
        ));
    }
    Ok(OpenedStaticFile {
        file,
        size,
        mime_type: mime_type_for_path(Path::new(name)),
        modified: meta.modified().ok(),
    })
}

#[cfg(unix)]
fn open_entry(dir: impl AsFd, name: &str, directory: bool) -> io::Result<OwnedFd> {
    let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    if directory {
        flags |= OFlags::DIRECTORY;
    }
    openat(dir, name, flags, Mode::empty()).map_err(|err| {
        let raw = err.raw_os_error();
        let kind = match err {
            rustix::io::Errno::LOOP => io::ErrorKind::InvalidInput,
            rustix::io::Errno::NOENT | rustix::io::Errno::NOTDIR => io::ErrorKind::NotFound,
            rustix::io::Errno::ISDIR if !directory => io::ErrorKind::NotFound,
            _ => io::ErrorKind::Other,
        };
        io::Error::from_raw_os_error(raw).with_kind(kind)
    })
}

#[cfg(not(any(unix, windows)))]
fn is_reparse_or_symlink(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

#[cfg(not(any(unix, windows)))]
fn open_portable(parent: &Path, name: &str) -> io::Result<File> {
    let path = parent.join(name);
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(&path)?;
    let meta = file.metadata()?;
    if is_reparse_or_symlink(&meta) {
        return Err(invalid_component());
    }
    Ok(file)
}

/// Formats `time` as an RFC 9110 IMF-fixdate string.
///
/// Returns `None` for timestamps before the Unix epoch.
#[must_use]
pub fn format_http_date(time: SystemTime) -> Option<String> {
    time.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(httpdate::fmt_http_date(time))
}

/// Parses an RFC 9110 HTTP-date string.
#[must_use]
pub fn parse_http_date(value: &str) -> Option<SystemTime> {
    // ASCII OWS-only trimming (RFC 9110 §5.5): values are preserved
    // Latin-1 strings, so a Unicode-aware `trim()` would also strip
    // obs-text bytes such as U+0085 (NEL) or U+00A0 (NBSP) and could
    // spuriously turn them into a matching HTTP-date validator.
    let trimmed = value.trim_matches(|c| c == ' ' || c == '\t');
    httpdate::parse_http_date(trimmed).ok()
}

#[cfg(unix)]
trait IoErrorKindExt {
    fn with_kind(self, kind: io::ErrorKind) -> io::Error;
}

#[cfg(unix)]
impl IoErrorKindExt for io::Error {
    fn with_kind(self, kind: io::ErrorKind) -> io::Error {
        io::Error::new(kind, self)
    }
}
