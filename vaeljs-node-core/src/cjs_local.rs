//! Confined local CommonJS resolution for an embedder-supplied root.
//!
//! Every resolve and every read canonicalizes and checks containment. A symlink
//! whose target leaves the root fails. Reads open the final path with
//! `O_NOFOLLOW` (Unix) or `FILE_FLAG_OPEN_REPARSE_POINT` (Windows) and `fstat`
//! that descriptor. Those flags cover only the last component, so after the
//! open this module walks the parent chain again and checks the opened
//! descriptor against the path.
//!
//! Linux fails closed on `/proc/self/fd/<fd>`. That readlink names the kernel
//! dentry of the descriptor itself, so a parent-directory symlink swap after
//! the walk is visible even if the path is swapped back before the second
//! walk. A missing `/proc` entry, a `(deleted)` suffix, or a path outside the
//! recorded root is a rejection, not a success.
//!
//! Windows and macOS keep `#![forbid(unsafe_code)]` and therefore cannot take
//! a root dirfd with `openat` or ask the kernel which path a handle names.
//! They re-check with pre- and post-open `O_NOFOLLOW` /
//! `FILE_FLAG_OPEN_REPARSE_POINT` and reject a reparse point. macOS also
//! compares `(dev, ino)`. Windows compares `file_size`, `creation_time`,
//! `last_write_time`, and `file_attributes` between the opened handle and the
//! post-open path. Those identity checks are not atomic with the open and are
//! not a substitute for the Linux `/proc` check.
//!
//! `.node` targets are passed to the engine's native policy, never read as
//! source. `.mjs` and `"type": "module"` targets fail with `ERR_REQUIRE_ESM`.
//!
//! This module does not install `Buffer`, `process`, or timers. It only decides
//! which bytes a confined `require()` may see.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use crate::url::file_url_to_path;

/// Maximum bytes read from one confined local CommonJS or JSON file (16 MiB).
pub const MAX_LOCAL_CJS_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// `nearest_type_is_module` memo: starting directory ->
/// `(is_module, package.json path, dev, ino, mtime_secs, mtime_nanos, len)`
/// for stamp validation (L4).
#[cfg(unix)]
type PackageTypeCache =
    std::collections::HashMap<PathBuf, (bool, PathBuf, u64, u64, i64, i64, u64)>;

/// Maximum `nearest_type_is_module` memo entries (L4). The cache is
/// cleared wholesale when full.
#[cfg(unix)]
const MAX_TYPE_CACHE: usize = 1024;

const MAX_PACKAGE_JSON_BYTES: u64 = 1024 * 1024;

/// Canonical root directory that confines local `require()`.
#[derive(Clone, Debug)]
pub struct LocalCjsRoot {
    canonical: PathBuf,
    /// Device and inode of `canonical` at construction. A later swap of the
    /// root directory itself fails the post-open check.
    #[cfg(unix)]
    root_dev: u64,
    #[cfg(unix)]
    root_ino: u64,
    /// Memoized `nearest_type_is_module` results keyed by starting
    /// directory, validated against the found `package.json`'s
    /// `(dev, ino, mtime, len)` plus a closer-manifest shadow check,
    /// so a swapped or shadowed manifest is never served stale
    /// (NMOD-02, L4). Positive results only; misses recompute. Bounded
    /// at [`MAX_TYPE_CACHE`] entries.
    #[cfg(unix)]
    type_cache: std::rc::Rc<std::cell::RefCell<PackageTypeCache>>,
}

/// A confined local resolve result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalCjsTarget {
    /// A package file inside the root.
    File {
        /// Canonical path used as the cache key and `__filename`.
        id: String,
        /// Parent directory used as `__dirname`.
        dirname: String,
        /// CommonJS source or JSON text.
        kind: LocalCjsKind,
    },
    /// A `node:` specifier. The caller checks whether this engine ships it.
    NodeBuiltin(String),
}

/// File kind a confined local `require()` may load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalCjsKind {
    /// CommonJS source.
    Cjs,
    /// JSON text. The runtime parses it.
    Json,
    /// Native addon; only the engine's synchronous native gate can open it.
    Native,
}

/// Failure from confined local resolution or a verified read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCjsError {
    /// Node-style code (`ERR_UNSUPPORTED`, `ERR_REQUIRE_ESM`, …).
    pub code: &'static str,
    /// Message safe to surface to the caller. Paths inside the root may appear;
    /// the message does not include file contents.
    pub message: String,
}

impl LocalCjsError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for LocalCjsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for LocalCjsError {}

impl LocalCjsRoot {
    /// Canonicalizes `dir` and rejects a path that is not an existing directory.
    pub fn open(dir: &Path) -> Result<Self, LocalCjsError> {
        let canonical = fs::canonicalize(dir).map_err(|err| {
            LocalCjsError::new(
                "ERR_UNSUPPORTED",
                format!(
                    "local CommonJS root `{}` cannot be canonicalized: {err}",
                    dir.display()
                ),
            )
        })?;
        let meta = fs::symlink_metadata(&canonical).map_err(|err| {
            LocalCjsError::new(
                "ERR_UNSUPPORTED",
                format!("local CommonJS root cannot be stated: {err}"),
            )
        })?;
        if !meta.is_dir() || is_symlink_or_reparse(&meta) {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "local CommonJS root must be a directory",
            ));
        }
        #[cfg(unix)]
        let (root_dev, root_ino) = {
            use std::os::unix::fs::MetadataExt as _;
            (meta.dev(), meta.ino())
        };
        Ok(Self {
            canonical,
            #[cfg(unix)]
            root_dev,
            #[cfg(unix)]
            root_ino,
            #[cfg(unix)]
            type_cache: std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashMap::new())),
        })
    }

    /// Whether `caller` may `createRequire` a file inside this root.
    ///
    /// The caller must be a local script inside this root. Missing identities
    /// and `npm://`, `http(s)://`, `gh://`, and `jsr://` callers are
    /// rejected even when `filename` is inside the root.
    pub fn caller_may_create_local(&self, caller: Option<&str>) -> bool {
        let Some(caller) = caller.map(str::trim).filter(|caller| !caller.is_empty()) else {
            return false;
        };
        if crate::cjs_caller::is_untrusted_frame(caller) || is_cross_boundary_caller(caller) {
            return false;
        }
        matches!(self.gate(caller), Ok(Some(_)))
    }

    /// Returns the canonical root directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.canonical
    }

    /// Returns whether `filename` (a path or `file:` URL) names an anchor
    /// inside this root.
    ///
    /// The anchor need not exist (Node accepts a nonexistent anchor file
    /// or a directory anchor): containment is proven through the longest
    /// existing ancestor, which must resolve inside the root with no
    /// escaping symlink, and the lexical tail below it must stay inside
    /// (NMOD-15). The returned id is the anchor path itself (existing
    /// canonical form when the anchor exists), so resolution from it
    /// behaves exactly as Node's.
    ///
    /// `Ok(None)` means the path is well-formed but outside the root. `Err` means
    /// the path could not be interpreted. A symlink that escapes is `Ok(None)`.
    pub fn gate(&self, filename: &str) -> Result<Option<(String, String)>, LocalCjsError> {
        let path = filename_to_path(filename)?;
        let path = match self.re_root_to_canonical(&path) {
            Ok(path) => path,
            Err(_) => return Ok(None),
        };
        if !lexical_inside(&self.canonical, &path) {
            return Ok(None);
        }
        // The root itself is a valid directory anchor.
        if path == self.canonical {
            return Ok(Some((path_id(&self.canonical), path_id(&self.canonical))));
        }
        // Walk up to the longest existing ancestor and confine it. Every
        // existing component is symlink-checked by `confined_canonical`;
        // the tail below it is lexical-only, so no filesystem object
        // escapes the proven ancestor.
        let mut ancestor = path.clone();
        let existing = loop {
            if ancestor == self.canonical {
                break Some(self.canonical.clone());
            }
            match self.confined_canonical(&ancestor) {
                Ok(canonical) => break Some(canonical),
                Err(err) if err.code == "ERR_MODULE_NOT_FOUND" => match ancestor.parent() {
                    Some(parent) if lexical_inside(&self.canonical, parent) => {
                        ancestor = parent.to_path_buf();
                    }
                    _ => break None,
                },
                Err(_) => break None,
            }
        };
        let Some(existing) = existing else {
            return Ok(None);
        };
        if !existing.starts_with(&self.canonical) {
            return Ok(None);
        }
        // Rebuild the anchor id: existing ancestor (canonical) + lexical
        // tail. When the ancestor is a file and a tail remains, the
        // anchor's directory is the file's parent plus the tail.
        let tail = path
            .strip_prefix(&ancestor)
            .map(|rest| rest.to_path_buf())
            .unwrap_or_default();
        let is_existing_dir = fs::symlink_metadata(&existing).is_ok_and(|meta| meta.is_dir());
        let base = if is_existing_dir || tail.as_os_str().is_empty() {
            existing.clone()
        } else {
            existing
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.canonical.clone())
        };
        let anchor = if tail.as_os_str().is_empty() {
            base
        } else {
            base.join(&tail)
        };
        if !lexical_inside(&self.canonical, &anchor) || anchor == self.canonical {
            // `anchor == root` only when the tail was empty above (handled);
            // keep the strict-inside requirement for the tail join.
            if anchor != self.canonical {
                return Ok(None);
            }
        }
        let dirname = anchor
            .parent()
            .filter(|parent| parent == &self.canonical || lexical_inside(&self.canonical, parent))
            .unwrap_or(self.canonical.as_path());
        let dirname = if is_existing_dir && tail.as_os_str().is_empty() {
            anchor.as_path()
        } else {
            dirname
        };
        Ok(Some((path_id(&anchor), path_id(dirname))))
    }

    /// Resolves `specifier` from `parent`, which must already be inside the root.
    pub fn resolve(
        &self,
        parent_id: &str,
        specifier: &str,
        is_bare_node_builtin: impl Fn(&str) -> bool,
    ) -> Result<LocalCjsTarget, LocalCjsError> {
        if specifier.is_empty() {
            return Err(LocalCjsError::new(
                "ERR_INVALID_ARG_VALUE",
                "require() specifier must not be empty",
            ));
        }
        if specifier.contains('\0') {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "NUL is not allowed from confined require()",
            ));
        }
        // UNC (`\\server\share`, `//server/share`) stays refused. Other
        // backslashes are separators so Windows `path.join(__dirname, "x")`
        // and `__dirname + "\\x.js"` stay inside the root. The normalized
        // path is still containment-checked.
        if is_unc_specifier(specifier) {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "UNC path is not allowed from confined require()",
            ));
        }
        let specifier = specifier.replace('\\', "/");
        let specifier = specifier.as_str();
        if is_unc_specifier(specifier) {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "UNC path is not allowed from confined require()",
            ));
        }
        #[cfg(not(windows))]
        if has_windows_drive_prefix(specifier) {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "absolute path is not allowed from confined require()",
            ));
        }
        if has_scheme_prefix(specifier, "node:") {
            let Some(id) = canonical_node_id(specifier) else {
                return Err(LocalCjsError::new(
                    "ERR_UNSUPPORTED",
                    "invalid node: specifier",
                ));
            };
            return Ok(LocalCjsTarget::NodeBuiltin(id));
        }
        if is_refused_scheme(specifier) {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "scheme is not allowed from confined require()",
            ));
        }
        if is_bare_node_builtin(specifier) {
            return Ok(LocalCjsTarget::NodeBuiltin(format!("node:{specifier}")));
        }
        if looks_like_bare(specifier) {
            return Err(LocalCjsError::new(
                "ERR_MODULE_NOT_FOUND",
                format!("package `{specifier}` is not declared inside the confined root"),
            ));
        }

        let parent = PathBuf::from(parent_id);
        let parent_dir = if parent.is_dir() {
            parent
        } else {
            parent
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.canonical.clone())
        };
        // `/etc/passwd` is not `Path::is_absolute()` on Windows. An absolute
        // drive path (`C:\...`) is still allowed when it re-roots inside this
        // root, so `require(path.join(__dirname, "x.js"))` keeps working.
        let joined = if specifier.starts_with('/') || Path::new(specifier).is_absolute() {
            PathBuf::from(specifier)
        } else {
            lexical_join(&parent_dir, specifier)
        };
        let joined = self.re_root_to_canonical(&joined)?;
        if !lexical_inside(&self.canonical, &joined) {
            return Err(outside_root());
        }
        self.probe(&joined)
    }

    /// Reads UTF-8 source for `id` after re-checking containment, file type, and size.
    ///
    /// The open uses [`Self::open_regular_file_confined`], so a symlink swap
    /// between the containment check and the read cannot follow outside the root.
    pub fn read_source(&self, id: &str) -> Result<String, LocalCjsError> {
        self.open_regular_file_confined(Path::new(id), MAX_LOCAL_CJS_FILE_BYTES as usize)
    }

    /// Opens one regular file that stays inside this root.
    ///
    /// 1. Walk each component under the canonical root and reject a symlink whose
    ///    target leaves the root.
    /// 2. Open the final path with `O_NOFOLLOW` on Unix, or with
    ///    `FILE_FLAG_OPEN_REPARSE_POINT` on Windows, so a last-component swap
    ///    cannot be followed.
    /// 3. `fstat` the opened descriptor (not the path): it must be a regular
    ///    file no larger than `max_bytes`.
    /// 4. Re-walk every parent, canonicalize again, and require the result to
    ///    stay inside the root. On Unix the path's `(dev, ino)` must match the
    ///    descriptor, and the root's `(dev, ino)` must still match construction.
    ///    On Linux `/proc/self/fd/<fd>` must resolve inside the root or the read
    ///    fails closed. On Windows the handle's size, times, and attributes
    ///    must match the post-open path, and neither metadata may be a reparse
    ///    point. macOS and Windows stay on `#![forbid(unsafe_code)]` and do not
    ///    have the Linux kernel dentry check.
    /// 5. Read at most `max_bytes + 1` bytes from the descriptor and reject a
    ///    longer body.
    pub fn open_regular_file_confined(
        &self,
        candidate: &Path,
        max_bytes: usize,
    ) -> Result<String, LocalCjsError> {
        let canonical = self.confined_canonical(candidate)?;
        if is_node_addon(&canonical) {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "native .node addons are not supported",
            ));
        }
        let file = open_nofollow(&canonical)?;
        let meta = file.metadata().map_err(|err| {
            LocalCjsError::new(
                "ERR_UNSUPPORTED",
                format!("cannot stat confined file: {err}"),
            )
        })?;
        if is_symlink_or_reparse(&meta) || !meta.is_file() {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "confined require() only reads regular files",
            ));
        }
        self.reverify_opened(&canonical, &file, &meta)?;
        if meta.len() > max_bytes as u64 {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                format!("confined file exceeds the {max_bytes}-byte limit"),
            ));
        }
        let mut buf = Vec::new();
        file.take(max_bytes as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|err| {
                LocalCjsError::new(
                    "ERR_UNSUPPORTED",
                    format!("cannot read confined file: {err}"),
                )
            })?;
        if buf.len() > max_bytes {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                format!("confined file exceeds the {max_bytes}-byte limit"),
            ));
        }
        String::from_utf8(buf)
            .map_err(|_| LocalCjsError::new("ERR_UNSUPPORTED", "confined file is not valid UTF-8"))
    }

    fn probe(&self, lexical: &Path) -> Result<LocalCjsTarget, LocalCjsError> {
        if let Some(target) = self.classify_existing(lexical)? {
            return Ok(target);
        }
        for suffix in [".js", ".json", ".cjs"] {
            let candidate = with_suffix(lexical, suffix);
            if let Some(target) = self.classify_existing(&candidate)? {
                return Ok(target);
            }
        }
        if lexical_inside(&self.canonical, lexical) {
            let pkg_json = lexical.join("package.json");
            if self.contained_regular_file(&pkg_json)?.is_some()
                && let Some(main) = self.read_package_main(&pkg_json)?
            {
                let main_path = lexical_join(lexical, &main);
                if lexical_inside(&self.canonical, &main_path) {
                    if let Some(target) = self.classify_existing(&main_path)? {
                        return Ok(target);
                    }
                    for suffix in [".js", ".json", ".cjs"] {
                        let candidate = with_suffix(&main_path, suffix);
                        if let Some(target) = self.classify_existing(&candidate)? {
                            return Ok(target);
                        }
                    }
                }
            }
            for name in ["index.js", "index.json", "index.cjs"] {
                let candidate = lexical.join(name);
                if let Some(target) = self.classify_existing(&candidate)? {
                    return Ok(target);
                }
            }
        }
        Err(LocalCjsError::new(
            "ERR_MODULE_NOT_FOUND",
            "cannot resolve confined require() specifier",
        ))
    }

    fn classify_existing(&self, lexical: &Path) -> Result<Option<LocalCjsTarget>, LocalCjsError> {
        // A `.node` request that resolves (through a final-component symlink or
        // another indirection) to a non-`.node` target is a native path error,
        // not a generic confinement refusal. Resolve for this check before the
        // regular-file walk so the specific error is reachable.
        if is_node_addon(lexical)
            && let Ok(resolved) = fs::canonicalize(lexical)
            && !is_node_addon(&resolved)
        {
            return Err(LocalCjsError::new(
                "ERR_NATIVE_PATH",
                "native addon target must have a .node extension",
            ));
        }
        let Some(canonical) = self.contained_regular_file(lexical)? else {
            return Ok(None);
        };
        if is_node_addon(lexical) && !is_node_addon(&canonical) {
            return Err(LocalCjsError::new(
                "ERR_NATIVE_PATH",
                "native addon target must have a .node extension",
            ));
        }
        let kind = self.classify_kind(&canonical)?;
        let dirname = canonical
            .parent()
            .map(path_id)
            .unwrap_or_else(|| path_id(&self.canonical));
        Ok(Some(LocalCjsTarget::File {
            id: path_id(&canonical),
            dirname,
            kind,
        }))
    }

    fn contained_regular_file(&self, lexical: &Path) -> Result<Option<PathBuf>, LocalCjsError> {
        let lexical = self.re_root_to_canonical(lexical)?;
        if !lexical_inside(&self.canonical, &lexical) {
            return Err(outside_root());
        }
        match self.confined_canonical(&lexical) {
            Ok(canonical) => {
                let meta = fs::symlink_metadata(&canonical).map_err(|err| {
                    LocalCjsError::new(
                        "ERR_MODULE_NOT_FOUND",
                        format!("cannot stat confined file: {err}"),
                    )
                })?;
                if meta.is_dir() {
                    return Ok(None);
                }
                if is_symlink_or_reparse(&meta) || !meta.is_file() {
                    return Err(LocalCjsError::new(
                        "ERR_UNSUPPORTED",
                        "confined require() only reads regular files",
                    ));
                }
                Ok(Some(canonical))
            }
            Err(err) if err.code == "ERR_MODULE_NOT_FOUND" => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Walks `candidate` under the canonical root.
    ///
    /// A missing component is `ERR_MODULE_NOT_FOUND`. A symlink whose canonical
    /// target leaves the root, or a final-component symlink, is `ERR_UNSUPPORTED`.
    /// An intermediate symlink that stays inside the root is followed so a
    /// directory link within the root still resolves, and the final open still
    /// refuses a swapped symlink.
    fn confined_canonical(&self, candidate: &Path) -> Result<PathBuf, LocalCjsError> {
        let candidate = self.re_root_to_canonical(candidate)?;
        if !lexical_inside(&self.canonical, &candidate) {
            return Err(outside_root());
        }
        let relative = relative_components(&self.canonical, &candidate)?;
        if relative.is_empty() {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "require() path escaped the confined local CommonJS root",
            ));
        }
        let mut current = self.canonical.clone();
        for (index, component) in relative.iter().enumerate() {
            let next = current.join(component);
            let meta = match fs::symlink_metadata(&next) {
                Ok(meta) => meta,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    return Err(LocalCjsError::new(
                        "ERR_MODULE_NOT_FOUND",
                        "confined file not found",
                    ));
                }
                Err(err) => {
                    return Err(LocalCjsError::new(
                        "ERR_MODULE_NOT_FOUND",
                        format!("cannot stat confined path: {err}"),
                    ));
                }
            };
            let is_last = index + 1 == relative.len();
            if is_symlink_or_reparse(&meta) {
                let resolved = fs::canonicalize(&next).map_err(|_| {
                    LocalCjsError::new(
                        "ERR_UNSUPPORTED",
                        "require() path escaped the confined local CommonJS root",
                    )
                })?;
                if !resolved.starts_with(&self.canonical) {
                    return Err(LocalCjsError::new(
                        "ERR_UNSUPPORTED",
                        "require() path escaped the confined local CommonJS root",
                    ));
                }
                if is_last {
                    return Err(LocalCjsError::new(
                        "ERR_UNSUPPORTED",
                        "confined require() refuses a symbolic link",
                    ));
                }
                current = resolved;
                continue;
            }
            current = next;
        }
        if !current.starts_with(&self.canonical) || current == self.canonical {
            return Err(LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "require() path escaped the confined local CommonJS root",
            ));
        }
        Ok(current)
    }

    /// Post-open confinement check.
    ///
    /// The first walk can lose a race if a parent directory is replaced by a
    /// symlink or junction after it is stated and before `open`. This repeats
    /// the walk and the canonical `starts_with` check, then binds the opened
    /// descriptor to that path. Linux asks the kernel which dentry the
    /// descriptor names (`/proc/self/fd`). Windows and macOS keep
    /// `#![forbid(unsafe_code)]` and compare pre/post-open `O_NOFOLLOW` /
    /// reparse metadata instead: macOS uses `(dev, ino)`, Windows uses
    /// `file_size`, `creation_time`, `last_write_time`, and `file_attributes`.
    fn reverify_opened(
        &self,
        opened_path: &Path,
        file: &File,
        fd_meta: &fs::Metadata,
    ) -> Result<(), LocalCjsError> {
        self.verify_root_identity()?;
        let walked = self.confined_canonical(opened_path)?;
        if !walked.starts_with(&self.canonical) || walked == self.canonical {
            return Err(escaped());
        }
        let canonical = fs::canonicalize(opened_path).map_err(|_| escaped())?;
        if !canonical.starts_with(&self.canonical) || canonical == self.canonical {
            return Err(escaped());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let post = fs::symlink_metadata(opened_path).map_err(|_| escaped())?;
            if is_symlink_or_reparse(&post)
                || (post.dev(), post.ino()) != (fd_meta.dev(), fd_meta.ino())
            {
                return Err(escaped());
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;
            let post_meta = fs::symlink_metadata(opened_path).map_err(|_| escaped())?;
            // Not a kernel path for the handle. Reject a reparse point on
            // either side and require the safe identity fields to match.
            if is_symlink_or_reparse(&post_meta)
                || is_symlink_or_reparse(fd_meta)
                || !post_meta.is_file()
                || !fd_meta.is_file()
                || post_meta.file_size() != fd_meta.file_size()
                || post_meta.last_write_time() != fd_meta.last_write_time()
                || post_meta.creation_time() != fd_meta.creation_time()
                || post_meta.file_attributes() != fd_meta.file_attributes()
            {
                return Err(escaped());
            }
        }
        #[cfg(target_os = "linux")]
        verify_opened_fd(file, &self.canonical)?;
        #[cfg(not(target_os = "linux"))]
        let _ = file;
        Ok(())
    }

    fn verify_root_identity(&self) -> Result<(), LocalCjsError> {
        let meta = fs::symlink_metadata(&self.canonical).map_err(|_| escaped())?;
        if !meta.is_dir() || is_symlink_or_reparse(&meta) {
            return Err(escaped());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if (meta.dev(), meta.ino()) != (self.root_dev, self.root_ino) {
                return Err(escaped());
            }
        }
        Ok(())
    }

    fn classify_kind(&self, path: &Path) -> Result<LocalCjsKind, LocalCjsError> {
        let ext = extension_lower(path);
        if matches!(ext.as_deref(), Some("mjs" | "mts" | "vjs" | "vts")) {
            return Err(LocalCjsError::new(
                "ERR_REQUIRE_ESM",
                "cannot require() an ECMAScript module: ERR_REQUIRE_ESM",
            ));
        }
        if ext.as_deref() == Some("json") {
            return Ok(LocalCjsKind::Json);
        }
        if ext.as_deref() == Some("node") {
            return Ok(LocalCjsKind::Native);
        }
        if ext.as_deref() == Some("js") && self.nearest_type_is_module(path)? {
            return Err(LocalCjsError::new(
                "ERR_REQUIRE_ESM",
                "cannot require() an ECMAScript module: ERR_REQUIRE_ESM",
            ));
        }
        Ok(LocalCjsKind::Cjs)
    }

    /// Whether a `package.json` created in a directory strictly between
    /// `start_dir` and the cached hit's directory now shadows that hit
    /// (L4).
    #[cfg(unix)]
    fn closer_package_json_shadows(&self, start_dir: &Path, pkg_path: &Path) -> bool {
        let Some(pkg_dir) = pkg_path.parent() else {
            return true;
        };
        let mut dir = start_dir.to_path_buf();
        loop {
            if dir == pkg_dir {
                return false;
            }
            if fs::symlink_metadata(dir.join("package.json")).is_ok() {
                return true;
            }
            if dir == self.canonical {
                return false;
            }
            let Some(parent) = dir.parent() else {
                return false;
            };
            if parent == dir {
                return false;
            }
            dir = parent.to_path_buf();
        }
    }

    fn nearest_type_is_module(&self, path: &Path) -> Result<bool, LocalCjsError> {
        let mut dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.canonical.clone());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let cached = self.type_cache.borrow().get(&dir).cloned();
            if let Some((is_module, pkg_path, dev, ino, mtime, mtime_nsec, len)) = cached
                && let Ok(meta) = fs::symlink_metadata(&pkg_path)
                && !is_symlink_or_reparse(&meta)
                && meta.dev() == dev
                && meta.ino() == ino
                && meta.mtime() == mtime
                && meta.mtime_nsec() == mtime_nsec
                && meta.len() == len
                && !self.closer_package_json_shadows(&dir, &pkg_path)
            {
                return Ok(is_module);
            }
            // Stale (L4): same-inode rewrite, removal, or a closer
            // manifest now shadows the cached ancestor hit.
            self.type_cache.borrow_mut().remove(&dir);
        }
        loop {
            if !dir.starts_with(&self.canonical) {
                return Ok(false);
            }
            let candidate = dir.join("package.json");
            match self.open_regular_file_confined(&candidate, MAX_PACKAGE_JSON_BYTES as usize) {
                Ok(text) => {
                    let is_module = json_string_field(&text, "type").as_deref() == Some("module");
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt as _;
                        if let Ok(meta) = fs::symlink_metadata(&candidate) {
                            let start_dir = path
                                .parent()
                                .map(Path::to_path_buf)
                                .unwrap_or_else(|| self.canonical.clone());
                            let mut cache = self.type_cache.borrow_mut();
                            if cache.len() >= MAX_TYPE_CACHE {
                                cache.clear();
                            }
                            cache.insert(
                                start_dir,
                                (
                                    is_module,
                                    candidate.clone(),
                                    meta.dev(),
                                    meta.ino(),
                                    meta.mtime(),
                                    meta.mtime_nsec(),
                                    meta.len(),
                                ),
                            );
                        }
                    }
                    return Ok(is_module);
                }
                Err(err) if err.code == "ERR_MODULE_NOT_FOUND" => {}
                Err(err) => return Err(err),
            }
            if dir == self.canonical {
                return Ok(false);
            }
            let Some(parent) = dir.parent() else {
                return Ok(false);
            };
            if parent == dir {
                return Ok(false);
            }
            dir = parent.to_path_buf();
        }
    }

    fn read_package_main(&self, path: &Path) -> Result<Option<String>, LocalCjsError> {
        match self.open_regular_file_confined(path, MAX_PACKAGE_JSON_BYTES as usize) {
            Ok(text) => Ok(json_string_field(&text, "main")),
            Err(err) if err.code == "ERR_MODULE_NOT_FOUND" => Ok(None),
            Err(err) => Err(err),
        }
    }
}

fn filename_to_path(filename: &str) -> Result<PathBuf, LocalCjsError> {
    if filename.is_empty() {
        return Err(LocalCjsError::new(
            "ERR_INVALID_ARG_TYPE",
            "filename must be a non-empty string or file URL",
        ));
    }
    if has_scheme_prefix(filename, "file:") {
        return file_url_to_path(filename).map_err(|_| {
            LocalCjsError::new("ERR_INVALID_ARG_TYPE", "filename is not a valid file URL")
        });
    }
    if filename.contains(':') && !Path::new(filename).is_absolute() {
        return Err(LocalCjsError::new(
            "ERR_UNSUPPORTED",
            "createRequire() filename scheme is not a confined local path",
        ));
    }
    Ok(PathBuf::from(filename))
}

fn relative_components(
    root: &Path,
    candidate: &Path,
) -> Result<Vec<std::ffi::OsString>, LocalCjsError> {
    let root_comps: Vec<_> = root.components().collect();
    let cand_comps: Vec<_> = candidate.components().collect();
    if cand_comps.len() < root_comps.len() || cand_comps[..root_comps.len()] != root_comps[..] {
        return Err(LocalCjsError::new(
            "ERR_UNSUPPORTED",
            "require() path escaped the confined local CommonJS root",
        ));
    }
    let mut out = Vec::new();
    for component in cand_comps.iter().skip(root_comps.len()) {
        match component {
            Component::Normal(part) => out.push(part.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                if out.pop().is_none() {
                    return Err(LocalCjsError::new(
                        "ERR_UNSUPPORTED",
                        "require() path escaped the confined local CommonJS root",
                    ));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(LocalCjsError::new(
                    "ERR_UNSUPPORTED",
                    "require() path escaped the confined local CommonJS root",
                ));
            }
        }
    }
    Ok(out)
}

fn is_unc_specifier(specifier: &str) -> bool {
    specifier.starts_with("\\\\") || specifier.starts_with("//") || specifier.starts_with('\\')
}

#[cfg(not(windows))]
fn has_windows_drive_prefix(specifier: &str) -> bool {
    let bytes = specifier.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_symlink_or_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

#[cfg(unix)]
const fn unix_o_nofollow() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        ))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0x20000
    }
}

fn open_nofollow(path: &Path) -> Result<File, LocalCjsError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path).map_err(|err| {
        if fs::symlink_metadata(path).is_ok_and(|meta| is_symlink_or_reparse(&meta)) {
            return LocalCjsError::new(
                "ERR_UNSUPPORTED",
                "confined require() refuses a symbolic link",
            );
        }
        let code = if err.kind() == io::ErrorKind::NotFound {
            "ERR_MODULE_NOT_FOUND"
        } else {
            "ERR_UNSUPPORTED"
        };
        LocalCjsError::new(code, format!("cannot read confined file: {err}"))
    })
}

/// Linux fail-closed check of the kernel dentry behind `file`.
///
/// `/proc/self/fd/<fd>` names the opened descriptor, not the path string, so a
/// parent symlink swapped in after the walk is visible here. Any `read_link`
/// failure, a `(deleted)` suffix, or a target outside `root` is
/// `ERR_UNSUPPORTED`. A missing `/proc` is not treated as success.
#[cfg(target_os = "linux")]
fn verify_opened_fd(file: &File, root: &Path) -> Result<(), LocalCjsError> {
    use std::os::unix::io::AsRawFd;
    let link = format!("/proc/self/fd/{}", file.as_raw_fd());
    let target = fs::read_link(&link).map_err(|_| escaped())?;
    let display = target.to_string_lossy();
    if display.ends_with(" (deleted)") || !target.starts_with(root) || target == root {
        return Err(escaped());
    }
    Ok(())
}

fn escaped() -> LocalCjsError {
    LocalCjsError::new(
        "ERR_UNSUPPORTED",
        "require() read escaped the confined local CommonJS root",
    )
}

fn outside_root() -> LocalCjsError {
    LocalCjsError::new(
        "ERR_UNSUPPORTED",
        "require() path escaped the confined local CommonJS root",
    )
}

/// Maps a caller path onto the canonical root without walking inside it.
///
/// [`LocalCjsRoot::open`] stores the canonical directory (`/private/var/...`
/// on macOS, `\\?\C:\...` on Windows). Callers may still pass the path they
/// opened (`/var/...` or `C:\...`). A Windows `path_id` / `__dirname` path is
/// `C:\...` (or `C:/...` after separator normalization) and is not a component
/// prefix of `\\?\C:\...`, so that form is re-rooted lexically before any
/// filesystem walk. Ancestors at or above that boundary are canonicalized
/// only to recover a remaining alias. The relative tail is joined lexically
/// and is never canonicalized; `confined_canonical` still walks each
/// component under the root with `symlink_metadata`.
impl LocalCjsRoot {
    fn re_root_to_canonical(&self, candidate: &Path) -> Result<PathBuf, LocalCjsError> {
        let normalized = lexical_normalize(candidate);
        if lexical_inside(&self.canonical, &normalized) {
            return Ok(normalized);
        }
        #[cfg(windows)]
        if let Some(re_rooted) = re_root_verbatim_disk(&self.canonical, &normalized) {
            return Ok(re_rooted);
        }
        if let Some(start) = normalized.parent() {
            let mut ancestor = start.to_path_buf();
            loop {
                if let Ok(canon) = fs::canonicalize(&ancestor)
                    && canon == self.canonical
                {
                    return join_unwalked_tail(&self.canonical, &ancestor, &normalized);
                }
                let Some(parent) = ancestor.parent() else {
                    break;
                };
                if parent == ancestor {
                    break;
                }
                ancestor = parent.to_path_buf();
            }
        }
        // The candidate may be the root directory itself under an
        // aliased path (Windows 8.3 short names, or a symlinked
        // parent): `normalized.parent()` would start above the root.
        // `canon == self.canonical` proves it resolves to exactly the
        // canonical root, not outside it. This exact-root check runs
        // after the strict ancestor loop so a path through a symlink
        // inside the root (`alias_root/sym_to_root -> root`) re-roots
        // at `alias_root` first and is then rejected for its final
        // symlink component by `confined_canonical`, while an aliased
        // root directory itself (`alias_root -> root`) still succeeds.
        if let Ok(canon) = fs::canonicalize(&normalized)
            && canon == self.canonical
        {
            return Ok(self.canonical.clone());
        }
        Err(outside_root())
    }
}

/// Lexically normalizes `.` and `..` without touching the filesystem.
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::ParentDir) | None => out.push(component.as_os_str()),
                Some(Component::RootDir | Component::Prefix(_) | Component::CurDir) => {}
            },
            Component::Normal(_) | Component::RootDir | Component::Prefix(_) => {
                out.push(component.as_os_str());
            }
        }
    }
    out
}

/// Maps `C:\root\tail` onto a canonical `\\?\C:\root` without touching the filesystem.
///
/// `fs::canonicalize` stores `\\?\C:\...`. Runtime `__filename` / `__dirname`
/// and `require(path.join(__dirname, "x.js"))` pass the stripped `C:\...`
/// form, which [`LocalCjsRoot::resolve`] then turns into `C:/...`. Those
/// prefixes are not equal as [`Component`]s, so [`lexical_inside`] misses a
/// path that is inside the root. Verbatim UNC (`\\?\UNC\...`) is left
/// unchanged and is not re-rooted here.
#[cfg(windows)]
fn re_root_verbatim_disk(canonical: &Path, normalized: &Path) -> Option<PathBuf> {
    let canonical_text = canonical.to_string_lossy();
    let stripped = strip_verbatim_disk_prefix(&canonical_text);
    if stripped.as_str() == canonical_text.as_ref() {
        return None;
    }
    let stripped_root = Path::new(stripped.as_str());
    if !lexical_inside(stripped_root, normalized) {
        return None;
    }
    join_unwalked_tail(canonical, stripped_root, normalized).ok()
}

/// Joins the raw, unwalked tail of `full` after `ancestor` onto `canonical`.
///
/// The tail must be non-empty and contain only [`Component::Normal`]. A `..`
/// or a root component here would let a path escape after the boundary match.
fn join_unwalked_tail(
    canonical: &Path,
    ancestor: &Path,
    full: &Path,
) -> Result<PathBuf, LocalCjsError> {
    let ancestor_comps: Vec<_> = ancestor.components().collect();
    let full_comps: Vec<_> = full.components().collect();
    if full_comps.len() <= ancestor_comps.len()
        || full_comps[..ancestor_comps.len()] != ancestor_comps
    {
        return Err(outside_root());
    }
    let mut joined = canonical.to_path_buf();
    for component in full_comps.iter().skip(ancestor_comps.len()) {
        match component {
            Component::Normal(part) => joined.push(part),
            _ => return Err(outside_root()),
        }
    }
    Ok(joined)
}

fn is_cross_boundary_caller(caller: &str) -> bool {
    let lower = caller.trim().to_ascii_lowercase();
    lower.starts_with("npm:")
        || lower.starts_with("https:")
        || lower.starts_with("http:")
        || lower.starts_with("gh:")
        || lower.starts_with("github:")
        || lower.starts_with("jsr:")
        || lower.starts_with("node:")
        || lower.starts_with("vael:")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
}

/// Reads a top-level JSON string field without pulling a parser dependency.
fn json_string_field(text: &str, field: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => {
                let start = i + 1;
                let mut j = start;
                let mut esc = false;
                while j < bytes.len() {
                    if esc {
                        esc = false;
                        j += 1;
                        continue;
                    }
                    if bytes[j] == b'\\' {
                        esc = true;
                        j += 1;
                        continue;
                    }
                    if bytes[j] == b'"' {
                        break;
                    }
                    j += 1;
                }
                if j >= bytes.len() {
                    return None;
                }
                let key = &text[start..j];
                i = j + 1;
                if depth == 1 && key == field {
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b':' {
                        i += 1;
                        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                            i += 1;
                        }
                        if i < bytes.len() && bytes[i] == b'"' {
                            return read_json_string(text, i);
                        }
                    }
                    return None;
                }
                in_string = false;
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

fn read_json_string(text: &str, quote_at: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = quote_at + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i += 1;
            if i >= bytes.len() {
                return None;
            }
            match bytes[i] {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                _ => return None,
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            return Some(out);
        }
        let ch = text[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    None
}

fn lexical_join(base: &Path, specifier: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for component in Path::new(specifier).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
            Component::RootDir | Component::Prefix(_) => {
                out = PathBuf::from(specifier);
                break;
            }
        }
    }
    out
}

fn lexical_inside(root: &Path, path: &Path) -> bool {
    let mut depth = 0i32;
    let root_comps: Vec<_> = root.components().collect();
    let path_comps: Vec<_> = path.components().collect();
    if path_comps.len() < root_comps.len() {
        return false;
    }
    if path_comps[..root_comps.len()] != root_comps[..] {
        return false;
    }
    for component in path_comps.iter().skip(root_comps.len()) {
        match component {
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut text = path.as_os_str().to_os_string();
    text.push(suffix);
    PathBuf::from(text)
}

fn extension_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

fn is_node_addon(path: &Path) -> bool {
    extension_lower(path).as_deref() == Some("node")
}

/// Identity string for `__filename` and `__dirname`.
///
/// Windows `fs::canonicalize` returns a verbatim `\\?\` path. A regular drive
/// path is stripped to `C:\...` so `require(path.join(__dirname, "x.js"))` does
/// not start with `\\` and fail `is_unc_specifier`. Verbatim UNC
/// (`\\?\UNC\...`) is left unchanged.
fn path_id(path: &Path) -> String {
    strip_verbatim_disk_prefix(&path.to_string_lossy())
}

/// `\\?\C:\...` becomes `C:\...`. `\\?\UNC\...` is unchanged.
fn strip_verbatim_disk_prefix(text: &str) -> String {
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return text.to_owned();
    };
    let bytes = rest.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return rest.to_owned();
    }
    text.to_owned()
}

fn looks_like_bare(specifier: &str) -> bool {
    !specifier.starts_with('.')
        && !specifier.starts_with('/')
        && !specifier.contains(':')
        && !Path::new(specifier).is_absolute()
}

fn has_scheme_prefix(specifier: &str, prefix: &str) -> bool {
    specifier.len() >= prefix.len()
        && specifier
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn is_refused_scheme(specifier: &str) -> bool {
    const REFUSED: &[&str] = &[
        "file:", "http:", "https:", "gh:", "github:", "jsr:", "data:", "blob:", "npm:", "vael:",
    ];
    REFUSED
        .iter()
        .any(|prefix| has_scheme_prefix(specifier, prefix))
}

fn canonical_node_id(specifier: &str) -> Option<String> {
    let rest = specifier.get(5..)?;
    if rest.is_empty() || rest.contains(':') || rest.contains('\\') || rest.contains('\0') {
        return None;
    }
    Some(format!("node:{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn root_with(files: &[(&str, &str)]) -> (tempfile::TempDir, LocalCjsRoot) {
        let dir = tempfile::tempdir().unwrap();
        for (rel, body) in files {
            let path = dir.path().join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, body).unwrap();
        }
        let root = LocalCjsRoot::open(dir.path()).unwrap();
        (dir, root)
    }

    #[test]
    fn relative_json_and_escape_are_confined() {
        let (_dir, root) = root_with(&[
            ("dist/index.js", "module.exports = 1;\n"),
            ("dist/helper.js", "module.exports = 2;\n"),
            ("dist/data.json", "{\"ok\":true}\n"),
            ("outside.js", "module.exports = 3;\n"),
        ]);
        let index = root.resolve(
            &root.path().join("dist/index.js").to_string_lossy(),
            "./helper.js",
            |_| false,
        );
        assert!(matches!(
            index,
            Ok(LocalCjsTarget::File {
                kind: LocalCjsKind::Cjs,
                ..
            })
        ));
        let json = root
            .resolve(
                &root.path().join("dist/index.js").to_string_lossy(),
                "./data.json",
                |_| false,
            )
            .unwrap();
        assert!(matches!(
            json,
            LocalCjsTarget::File {
                kind: LocalCjsKind::Json,
                ..
            }
        ));
        let inside = root.resolve(
            &root.path().join("dist/index.js").to_string_lossy(),
            "../outside.js",
            |_| false,
        );
        assert!(
            inside.is_ok(),
            "../outside.js stays inside this fixture root"
        );
        let outside = root.resolve(
            &root.path().join("dist/index.js").to_string_lossy(),
            "/etc/passwd",
            |_| false,
        );
        assert!(outside.is_err());
        assert_eq!(outside.unwrap_err().code, "ERR_UNSUPPORTED");
    }

    #[test]
    fn node_extension_is_classified_as_native() {
        let (_dir, root) = root_with(&[("addon.node", ""), ("main.js", "")]);
        let parent = path_id(&root.path().join("main.js"));
        let resolved = root
            .resolve(&parent, "./addon.node", |_| false)
            .expect("a regular .node file resolves");
        assert!(matches!(
            resolved,
            LocalCjsTarget::File {
                kind: LocalCjsKind::Native,
                ..
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn node_symlink_to_non_node_reports_native_path() {
        let (dir, root) = root_with(&[("helper.js", "module.exports = 1;\n"), ("main.js", "")]);
        std::os::unix::fs::symlink(dir.path().join("helper.js"), dir.path().join("alias.node"))
            .unwrap();
        let parent = path_id(&root.path().join("main.js"));
        let error = root
            .resolve(&parent, "./alias.node", |_| false)
            .expect_err("a .node symlink to a non-.node target is refused");
        assert_eq!(error.code, "ERR_NATIVE_PATH");
    }

    #[test]
    fn windows_separators_stay_inside_and_unc_is_refused() {
        let (_dir, root) = root_with(&[("dist/helper.js", "module.exports = 1;\n")]);
        // Runtime `__filename` / `__dirname` come from `path_id`, which strips
        // a Windows `\\?\` drive prefix. `root.path()` is the verbatim
        // canonical form; passing it as a specifier starts with `\\` and is
        // refused as UNC before containment is checked.
        let parent = root.path().join("dist/index.js");
        let parent_id = path_id(&parent);
        let joined =
            path_id(&parent.parent().unwrap().join("helper.js")).replace("dist/", "dist\\");
        let resolved = root
            .resolve(&parent_id, &joined, |_| false)
            .expect("normalized path inside the root");
        assert!(matches!(resolved, LocalCjsTarget::File { .. }));
        let relative = root
            .resolve(&parent_id, ".\\helper.js", |_| false)
            .expect("backslash relative specifier");
        assert!(matches!(relative, LocalCjsTarget::File { .. }));
        let unc = root.resolve(&parent_id, "\\\\server\\share\\x.js", |_| false);
        assert_eq!(unc.unwrap_err().code, "ERR_UNSUPPORTED");
        let slash_unc = root.resolve(&parent_id, "//server/share/x.js", |_| false);
        assert_eq!(slash_unc.unwrap_err().code, "ERR_UNSUPPORTED");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_package_json_outside_root_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(
            outside.path().join("package.json"),
            r#"{"type":"commonjs","main":"../../../../etc/passwd"}"#,
        )
        .unwrap();
        fs::write(outside.path().join("secret.js"), "module.exports = 9;\n").unwrap();
        fs::create_dir_all(dir.path().join("pkg")).unwrap();
        fs::write(dir.path().join("pkg/index.js"), "module.exports = 1;\n").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("package.json"),
            dir.path().join("pkg/package.json"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.js"),
            dir.path().join("pkg/escape.js"),
        )
        .unwrap();
        let root = LocalCjsRoot::open(dir.path()).unwrap();
        let parent = root
            .path()
            .join("pkg/index.js")
            .to_string_lossy()
            .into_owned();
        let err = root
            .resolve(&parent, "./index.js", |_| false)
            .expect_err("symlinked package.json must not be followed");
        assert_eq!(err.code, "ERR_UNSUPPORTED");
        let source = root
            .read_source(&root.path().join("pkg/escape.js").to_string_lossy())
            .expect_err("symlinked module must not be followed");
        assert_eq!(source.code, "ERR_UNSUPPORTED");
        let direct = root.open_regular_file_confined(
            &root.path().join("pkg/package.json"),
            MAX_PACKAGE_JSON_BYTES as usize,
        );
        assert!(direct.is_err(), "symlinked package.json read must fail");
    }

    #[cfg(unix)]
    #[test]
    fn type_cache_revalidates_mtime_len_and_closer_shadow() {
        // L4: a same-inode rewrite (mtime/len stamp change) and a newly
        // created closer package.json must both invalidate the cached
        // ancestor determination.
        let (_dir, root) = root_with(&[
            ("package.json", "{\"type\":\"commonjs\"}"),
            ("pkg/index.js", "module.exports = 1;\n"),
        ]);
        let parent = path_id(&root.path().join("pkg/index.js"));
        let resolved = root
            .resolve(&parent, "./index.js", |_| false)
            .expect("commonjs nearest type resolves");
        assert!(matches!(resolved, LocalCjsTarget::File { .. }));
        // Closer manifest created after the ancestor hit was cached.
        fs::write(
            root.path().join("pkg/package.json"),
            "{\"type\":\"module\"}",
        )
        .unwrap();
        let err = root
            .resolve(&parent, "./index.js", |_| false)
            .expect_err("closer module manifest shadows the cached ancestor");
        assert_eq!(err.code, "ERR_REQUIRE_ESM");
        // Same-inode rewrite back to commonjs (len + mtime change).
        fs::write(
            root.path().join("pkg/package.json"),
            "{\"type\":\"commonjs\",\"name\":\"x\"}",
        )
        .unwrap();
        let resolved = root
            .resolve(&parent, "./index.js", |_| false)
            .expect("rewritten manifest revalidates to commonjs");
        assert!(matches!(resolved, LocalCjsTarget::File { .. }));
    }

    #[test]
    fn remote_caller_cannot_create_require_into_local_root() {
        let (_dir, root) = root_with(&[("helper.cjs", "module.exports = 1;\n")]);
        let file = root.path().join("helper.cjs");
        let file_s = file.to_string_lossy();
        assert!(!root.caller_may_create_local(None));
        assert!(!root.caller_may_create_local(Some("")));
        assert!(!root.caller_may_create_local(Some(crate::cjs_caller::UNTRUSTED_CALLER)));
        assert!(root.caller_may_create_local(Some(file_s.as_ref())));
        assert!(
            !root.caller_may_create_local(Some("npm://registry.npmjs.org/pkg/1.0.0/0/index.mjs"))
        );
        assert!(!root.caller_may_create_local(Some("https://example.com/x.js")));
        assert!(!root.caller_may_create_local(Some("http://example.com/x.js")));
        assert!(!root.caller_may_create_local(Some("gh://owner/repo/x.js")));
        assert!(!root.caller_may_create_local(Some("jsr://@scope/pkg/x.js")));
        assert!(!root.caller_may_create_local(Some("/etc/passwd")));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_parent_directory_outside_root_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.js"), "module.exports = 9;\n").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("legit")).unwrap();
        let root = LocalCjsRoot::open(dir.path()).unwrap();
        let err = root
            .read_source(&root.path().join("legit/secret.js").to_string_lossy())
            .expect_err("symlinked parent must not be followed");
        assert_eq!(err.code, "ERR_UNSUPPORTED");
        assert!(
            err.message.contains("escaped") || err.message.contains("symbolic link"),
            "{}",
            err.message
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn verify_opened_fd_fails_closed_outside_root() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let inside = dir.path().join("ok.js");
        fs::write(&inside, "module.exports = 1;\n").unwrap();
        let outside_file = outside.path().join("secret.js");
        fs::write(&outside_file, "module.exports = 9;\n").unwrap();
        let root = LocalCjsRoot::open(dir.path()).unwrap();
        let ok = File::open(&inside).unwrap();
        assert!(verify_opened_fd(&ok, root.path()).is_ok());
        let bad = File::open(&outside_file).unwrap();
        let err = verify_opened_fd(&bad, root.path()).expect_err("outside fd");
        assert_eq!(err.code, "ERR_UNSUPPORTED");
    }

    #[test]
    fn resolve_rejects_slash_absolute_specifier() {
        let (_dir, root) = root_with(&[("dist/index.js", "module.exports = 1;\n")]);
        let parent = root.path().join("dist/index.js");
        let err = root
            .resolve(&parent.to_string_lossy(), "/etc/passwd", |_| false)
            .expect_err("absolute slash specifier");
        assert_eq!(err.code, "ERR_UNSUPPORTED");
    }

    #[test]
    fn verbatim_disk_prefix_is_stripped_for_drive_paths_only() {
        assert_eq!(strip_verbatim_disk_prefix(r"\\?\C:\foo\bar"), r"C:\foo\bar");
        assert_eq!(
            strip_verbatim_disk_prefix(r"\\?\UNC\server\share"),
            r"\\?\UNC\server\share"
        );
        assert_eq!(strip_verbatim_disk_prefix(r"C:\foo"), r"C:\foo");
        assert_eq!(
            strip_verbatim_disk_prefix("/var/folders/x"),
            "/var/folders/x"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_alias_root_reroots_without_following_escapes() {
        let real = tempfile::tempdir().unwrap();
        let alias_parent = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(real.path().join("dist")).unwrap();
        fs::write(real.path().join("dist/index.js"), "module.exports = 1;\n").unwrap();
        fs::write(outside.path().join("secret.js"), "module.exports = 9;\n").unwrap();
        fs::write(
            alias_parent.path().join("outside.js"),
            "module.exports = 3;\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.js"),
            real.path().join("dist/escape.js"),
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.path(), real.path().join("legit")).unwrap();
        let alias_root = alias_parent.path().join("alias_root");
        std::os::unix::fs::symlink(real.path(), &alias_root).unwrap();

        let root = LocalCjsRoot::open(&alias_root).unwrap();
        let alias_file = alias_root.join("dist/index.js");
        let alias_file_s = alias_file.to_string_lossy();
        assert!(
            root.gate(&alias_file_s).unwrap().is_some(),
            "alias path must gate inside the canonical root"
        );
        let source = root
            .read_source(&alias_file_s)
            .expect("read via alias path");
        assert!(source.contains("module.exports = 1"));

        let file_escape = alias_root.join("dist/escape.js");
        let file_err = root
            .read_source(&file_escape.to_string_lossy())
            .expect_err("file symlink out of the root");
        assert_eq!(file_err.code, "ERR_UNSUPPORTED");
        assert!(root.gate(&file_escape.to_string_lossy()).unwrap().is_none());

        let dir_escape = alias_root.join("legit/secret.js");
        let dir_err = root
            .read_source(&dir_escape.to_string_lossy())
            .expect_err("directory symlink out of the root");
        assert_eq!(dir_err.code, "ERR_UNSUPPORTED");
        assert!(root.gate(&dir_escape.to_string_lossy()).unwrap().is_none());

        let lexical_escape = alias_root
            .join("dist")
            .join("..")
            .join("..")
            .join("outside.js");
        let lexical_err = root
            .read_source(&lexical_escape.to_string_lossy())
            .expect_err("lexical .. must not leave the root");
        assert_eq!(lexical_err.code, "ERR_UNSUPPORTED");
        assert!(
            root.gate(&lexical_escape.to_string_lossy())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn gate_accepts_nonexistent_and_directory_anchors_inside_root() {
        // NMOD-15: Node accepts `createRequire` anchors that do not exist
        // yet (and directory anchors); containment is proven through the
        // longest existing ancestor.
        let (_dir, root) = root_with(&[("dist/index.js", "module.exports = 1;\n")]);
        let dist = root.path().join("dist");
        // Nonexistent file directly inside an existing directory.
        let missing = dist.join("does-not-exist.mjs");
        let (id, dirname) = root
            .gate(&missing.to_string_lossy())
            .unwrap()
            .expect("nonexistent anchor inside the root must gate");
        assert_eq!(id, path_id(&missing));
        assert_eq!(dirname, path_id(&dist));
        // Nonexistent nested tail below an existing directory.
        let nested = dist.join("a/b/missing.mjs");
        let (id, _) = root
            .gate(&nested.to_string_lossy())
            .unwrap()
            .expect("nested nonexistent anchor must gate");
        assert_eq!(id, path_id(&nested));
        // Existing directory anchor.
        let (id, _) = root
            .gate(&dist.to_string_lossy())
            .unwrap()
            .expect("directory anchor must gate");
        assert_eq!(id, path_id(&dist));
        // Root itself as a directory anchor.
        assert!(root.gate(&root.path().to_string_lossy()).unwrap().is_some());
        // Nonexistent anchor escaping the root stays denied.
        let escape = root.path().join("../outside.mjs");
        assert!(root.gate(&escape.to_string_lossy()).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn gate_rejects_nonexistent_anchor_below_escaping_symlink() {
        let (dir, root) = root_with(&[("dist/index.js", "module.exports = 1;\n")]);
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
        let anchor = dir.path().join("link/missing.mjs");
        assert!(
            root.gate(&anchor.to_string_lossy()).unwrap().is_none(),
            "a nonexistent tail below an escaping symlink must not gate"
        );
    }

    #[test]
    fn gate_accepts_aliased_root_directory_and_resolves_lib_from_it() {
        // The candidate is the root directory itself under an aliased
        // path (a symlink on Unix; the verbatim-stripped canonical
        // path elsewhere, e.g. a Windows 8.3 short path). The ancestor
        // loop starts at `normalized.parent()` (above the root), so
        // this only gates via the exact-canonical-root check.
        let (_dir, root) = root_with(&[("lib.cjs", "module.exports = 42;\n")]);
        #[cfg(unix)]
        let _alias_parent = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let alias = {
            let link = _alias_parent.path().join("alias_root");
            std::os::unix::fs::symlink(_dir.path(), &link).unwrap();
            link
        };
        #[cfg(not(unix))]
        let alias = PathBuf::from(strip_verbatim_disk_prefix(&root.path().to_string_lossy()));
        let (id, dirname) = root
            .gate(&alias.to_string_lossy())
            .unwrap()
            .expect("aliased root directory must gate");
        assert_eq!(id, path_id(root.path()));
        assert_eq!(dirname, path_id(root.path()));
        let resolved = root
            .resolve(&id, "./lib.cjs", |_| false)
            .expect("lib.cjs resolves from the aliased root anchor");
        assert!(matches!(
            resolved,
            LocalCjsTarget::File {
                kind: LocalCjsKind::Cjs,
                ..
            }
        ));
        let resolved_via_alias = root
            .resolve(&alias.to_string_lossy(), "./lib.cjs", |_| false)
            .expect("lib.cjs resolves via the aliased parent path");
        assert!(matches!(
            resolved_via_alias,
            LocalCjsTarget::File {
                kind: LocalCjsKind::Cjs,
                ..
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn gate_rejects_aliased_symlink_inside_root_pointing_to_root() {
        let (dir, root) = root_with(&[("lib.cjs", "module.exports = 42;\n")]);
        std::os::unix::fs::symlink(dir.path(), dir.path().join("sym_to_root")).unwrap();
        let alias_parent = tempfile::tempdir().unwrap();
        let alias_root = alias_parent.path().join("alias_root");
        std::os::unix::fs::symlink(dir.path(), &alias_root).unwrap();
        assert!(
            root.gate(&alias_root.to_string_lossy()).unwrap().is_some(),
            "aliased root directory itself must still gate"
        );
        assert_eq!(
            root.gate(&alias_root.join("sym_to_root").to_string_lossy())
                .unwrap(),
            None,
            "aliased symlink inside the root pointing to the root must not gate"
        );
    }
}
