//! Bounded persistent REPL history and in-memory navigation.
//!
//! History is a UTF-8 JSON-lines file of strings, oldest first, shared by both
//! engines. Disk persistence is best-effort: any unsafe, malformed, oversized,
//! or unwritable file is reported once and leaves the file untouched while the
//! session keeps bounded in-memory navigation.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::os::dirs::{DirEnv, DirPlatform, local_data_dir_with, xdg_dirs_with};

/// Maximum distinct history entries retained.
pub const HISTORY_MAX_ENTRIES: usize = 1_000;
/// Maximum encoded history file bytes including every LF terminator.
pub const HISTORY_MAX_BYTES: usize = 1024 * 1024;
/// Maximum encoded bytes for one history record, excluding its LF.
pub const HISTORY_MAX_RECORD_BYTES: usize = 64 * 1024;

/// History source selection from CLI flags before environment resolution.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum HistoryChoice {
    /// Use `VAEL_REPL_HISTORY` when nonempty, otherwise the XDG state file.
    #[default]
    Default,
    /// Hard opt-out (`--no-history`); no file is statted, locked, or read.
    Disabled,
    /// Explicit `--history-file <path>`.
    Explicit(PathBuf),
}

/// Resolved history file path and whether missing parent directories may be
/// created privately (only for the default path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ResolvedHistory {
    Disabled,
    Default(PathBuf),
    Explicit(PathBuf),
}

/// Resolves the history path once after inline environment application.
///
/// `--no-history` and a present-but-empty `VAEL_REPL_HISTORY` are hard opt-outs
/// even when an explicit path was supplied. Explicit paths win over the
/// environment and relative paths resolve against `cwd`.
#[must_use]
pub fn resolve_history_path(env: &DirEnv, choice: &HistoryChoice, cwd: &Path) -> Option<PathBuf> {
    match resolve_history(env, choice, cwd) {
        ResolvedHistory::Disabled => None,
        ResolvedHistory::Default(path) | ResolvedHistory::Explicit(path) => Some(path),
    }
}

pub(crate) fn resolve_history(env: &DirEnv, choice: &HistoryChoice, cwd: &Path) -> ResolvedHistory {
    if matches!(choice, HistoryChoice::Disabled) {
        return ResolvedHistory::Disabled;
    }
    let configured = env.var("VAEL_REPL_HISTORY");
    if configured.as_deref() == Some("") {
        return ResolvedHistory::Disabled;
    }
    if let HistoryChoice::Explicit(path) = choice {
        let resolved = if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(path)
        };
        return ResolvedHistory::Explicit(resolved);
    }
    if let Some(path) = configured {
        let raw = PathBuf::from(path);
        let resolved = if raw.is_absolute() {
            raw
        } else {
            cwd.join(raw)
        };
        return ResolvedHistory::Explicit(resolved);
    }
    let dirs = xdg_dirs_with(env);
    let state = dirs.state_home.or_else(|| {
        if env.platform() == DirPlatform::Windows {
            local_data_dir_with(env)
        } else {
            None
        }
    });
    match state {
        Some(base) => ResolvedHistory::Default(base.join("vaeljs").join("repl_history")),
        None => ResolvedHistory::Disabled,
    }
}

#[derive(Debug)]
enum LoadError {
    Missing,
    Invalid(&'static str),
    Unsafe,
    Io(io::Error),
    Busy,
}

impl From<io::Error> for LoadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Bounded history store with RAM navigation and best-effort atomic disk writes.
#[derive(Debug)]
pub struct HistoryStore {
    entries: Vec<String>,
    entry_lens: Vec<usize>,
    entry_total: usize,
    dirty: Vec<(String, usize)>,
    dirty_bytes: usize,
    resolved: ResolvedHistory,
    persistence_enabled: bool,
    warning: Option<String>,
    warned_unsaved: bool,
}

impl HistoryStore {
    /// Opens history according to `choice` and the current environment.
    pub fn open(env: &DirEnv, choice: &HistoryChoice, cwd: &Path) -> Self {
        let resolved = resolve_history(env, choice, cwd);
        let mut store = Self {
            entries: Vec::new(),
            entry_lens: Vec::new(),
            entry_total: 0,
            dirty: Vec::new(),
            dirty_bytes: 0,
            resolved,
            persistence_enabled: false,
            warning: None,
            warned_unsaved: false,
        };
        store.initialize();
        store
    }

    /// Returns the resolved history path, if persistence is configured.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match &self.resolved {
            ResolvedHistory::Disabled => None,
            ResolvedHistory::Default(path) | ResolvedHistory::Explicit(path) => Some(path),
        }
    }

    /// Returns loaded and session entries, oldest first.
    #[must_use]
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Returns whether disk persistence is currently active.
    #[must_use]
    pub fn disk_enabled(&self) -> bool {
        self.persistence_enabled
    }

    /// Takes the single pending warning message, if any.
    pub fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }

    fn warn(&mut self, message: impl Into<String>) {
        if self.warning.is_none() {
            self.warning = Some(message.into());
        }
    }

    fn initialize(&mut self) {
        let path = match &self.resolved {
            ResolvedHistory::Disabled => return,
            ResolvedHistory::Default(path) => {
                let Some(parent) = path.parent() else {
                    self.warn(
                        "REPL_HISTORY: history path has no parent directory; history disabled",
                    );
                    return;
                };
                if let Err(error) = create_private_dirs(parent) {
                    self.warn(format!(
                        "REPL_HISTORY: cannot create history directory: {}",
                        error.kind()
                    ));
                    return;
                }
                path.clone()
            }
            ResolvedHistory::Explicit(path) => {
                let Some(parent) = path.parent() else {
                    self.warn(
                        "REPL_HISTORY: history path has no parent directory; history disabled",
                    );
                    return;
                };
                match validate_parent(parent) {
                    Ok(()) => {}
                    Err(message) => {
                        self.warn(message);
                        return;
                    }
                }
                path.clone()
            }
        };
        self.persistence_enabled = true;
        match self.locked_section(&path, true) {
            Ok(Some(entries)) => self.set_loaded_entries(entries),
            Ok(None) => {}
            Err(LoadError::Busy) => {
                // Another writer is active; start with an empty in-memory view
                // and merge the file on the next save.
            }
            Err(LoadError::Missing) => {}
            Err(LoadError::Invalid(reason)) => {
                self.persistence_enabled = false;
                self.warn(format!(
                    "REPL_HISTORY: ignoring invalid history file ({reason}); history disabled"
                ));
            }
            Err(LoadError::Unsafe) => {
                self.persistence_enabled = false;
                self.warn(
                    "REPL_HISTORY: refusing unsafe history file or lock permissions; history disabled",
                );
            }
            Err(LoadError::Io(error)) => {
                self.persistence_enabled = false;
                self.warn(format!(
                    "REPL_HISTORY: cannot load history ({error_kind}); history disabled",
                    error_kind = error.kind()
                ));
            }
        }
    }

    /// Records one submitted source entry if it qualifies for history.
    pub fn record(&mut self, source: &str) {
        if source.trim().is_empty() || source.starts_with(' ') {
            return;
        }
        // JSON encoding adds at least two quote bytes; reject oversized raw
        // input before serializing.
        if source.len().saturating_add(2) > HISTORY_MAX_RECORD_BYTES {
            return;
        }
        let Ok(encoded) = serde_json::to_string(source) else {
            return;
        };
        if encoded.len() > HISTORY_MAX_RECORD_BYTES {
            return;
        }
        let encoded_len = encoded.len() + 1;
        self.push_entry(source.to_owned(), encoded_len);
        if self.persistence_enabled {
            let mut removed = 0usize;
            if self.dirty.iter().any(|(existing, _)| existing == source) {
                self.dirty.retain(|(existing, length)| {
                    if existing == source {
                        removed = removed.saturating_add(*length);
                        false
                    } else {
                        true
                    }
                });
                self.dirty_bytes = self.dirty_bytes.saturating_sub(removed);
            }
            self.dirty.push((source.to_owned(), encoded_len));
            self.dirty_bytes = self.dirty_bytes.saturating_add(encoded_len);
            while self.dirty.len() > HISTORY_MAX_ENTRIES
                || (self.dirty_bytes > HISTORY_MAX_BYTES && self.dirty.len() > 1)
            {
                let (_, old_len) = self.dirty.remove(0);
                self.dirty_bytes = self.dirty_bytes.saturating_sub(old_len);
            }
            self.try_persist();
        }
    }

    fn push_entry(&mut self, entry: String, encoded_len: usize) {
        if let Some(position) = self.entries.iter().position(|existing| existing == &entry) {
            self.entries.remove(position);
            let old = self.entry_lens.remove(position);
            self.entry_total = self.entry_total.saturating_sub(old);
        }
        self.entries.push(entry);
        self.entry_lens.push(encoded_len);
        self.entry_total = self.entry_total.saturating_add(encoded_len);
        while self.entries.len() > HISTORY_MAX_ENTRIES
            || (self.entry_total > HISTORY_MAX_BYTES && self.entries.len() > 1)
        {
            self.entries.remove(0);
            let old = self.entry_lens.remove(0);
            self.entry_total = self.entry_total.saturating_sub(old);
        }
    }

    fn set_loaded_entries(&mut self, entries: Vec<String>) {
        self.entries.clear();
        self.entry_lens.clear();
        self.entry_total = 0;
        for entry in entries {
            let Ok(encoded) = serde_json::to_string(&entry) else {
                continue;
            };
            if encoded.len() > HISTORY_MAX_RECORD_BYTES {
                continue;
            }
            let encoded_len = encoded.len() + 1;
            self.entries.push(entry);
            self.entry_lens.push(encoded_len);
            self.entry_total = self.entry_total.saturating_add(encoded_len);
        }
    }

    /// Flushes any pending entries on clean exit.
    pub fn flush(&mut self) {
        if self.persistence_enabled && !self.dirty.is_empty() {
            self.try_persist();
        }
        if self.persistence_enabled && !self.dirty.is_empty() && !self.warned_unsaved {
            self.warned_unsaved = true;
            self.warn("REPL_HISTORY: some history entries could not be saved");
        }
    }

    fn try_persist(&mut self) {
        let (ResolvedHistory::Default(path) | ResolvedHistory::Explicit(path)) =
            self.resolved.clone()
        else {
            return;
        };
        match self.write_merged(&path) {
            Ok(()) => {
                self.dirty.clear();
                self.dirty_bytes = 0;
            }
            Err(LoadError::Busy) => {
                // Retained in the bounded dirty queue for the next submission.
            }
            Err(LoadError::Invalid(reason)) => {
                self.persistence_enabled = false;
                self.warn(format!(
                    "REPL_HISTORY: refusing to overwrite invalid history file ({reason}); history disabled"
                ));
            }
            Err(LoadError::Unsafe) => {
                self.persistence_enabled = false;
                self.warn("REPL_HISTORY: refusing unsafe history path; history disabled");
            }
            Err(LoadError::Io(error)) => {
                self.persistence_enabled = false;
                self.warn(format!(
                    "REPL_HISTORY: cannot save history ({error_kind}); history disabled",
                    error_kind = error.kind()
                ));
            }
            Err(LoadError::Missing) => {}
        }
    }

    fn locked_section(
        &mut self,
        path: &Path,
        load_only: bool,
    ) -> Result<Option<Vec<String>>, LoadError> {
        let lock = open_lock_file(path)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(LoadError::Busy),
            Err(TryLockError::Error(error)) => return Err(LoadError::Io(error)),
        }
        if load_only {
            let entries = match read_history_file(path) {
                Ok(entries) => Some(entries),
                Err(LoadError::Missing) => None,
                Err(other) => return Err(other),
            };
            return Ok(entries);
        }
        let _ = load_only;
        Ok(None)
    }

    fn write_merged(&mut self, path: &Path) -> Result<(), LoadError> {
        let parent = path.parent().ok_or(LoadError::Unsafe)?;
        validate_parent(parent).map_err(|_| LoadError::Unsafe)?;
        let lock = open_lock_file(path)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(LoadError::Busy),
            Err(TryLockError::Error(error)) => return Err(LoadError::Io(error)),
        }
        let current = match read_history_file(path) {
            Ok(entries) => entries,
            Err(LoadError::Missing) => Vec::new(),
            Err(other) => return Err(other),
        };
        let mut merged = BoundedHistory::new();
        for entry in current {
            merged.push(entry)?;
        }
        for (entry, _) in &self.dirty {
            merged.push(entry.clone())?;
        }
        let bytes = merged.render()?;
        write_atomic(parent, path, &bytes)?;
        Ok(())
    }
}

struct BoundedHistory {
    entries: Vec<String>,
    encoded: Vec<String>,
    total: usize,
}

impl BoundedHistory {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            encoded: Vec::new(),
            total: 0,
        }
    }

    fn push(&mut self, entry: String) -> Result<(), LoadError> {
        let encoded = serde_json::to_string(&entry).map_err(|_| LoadError::Unsafe)?;
        if encoded.len() > HISTORY_MAX_RECORD_BYTES {
            return Err(LoadError::Invalid("record exceeds 64 KiB"));
        }
        if let Some(position) = self.entries.iter().position(|existing| existing == &entry) {
            self.entries.remove(position);
            let old = self.encoded.remove(position);
            self.total = self.total.saturating_sub(old.len() + 1);
        }
        self.total = self.total.saturating_add(encoded.len()).saturating_add(1);
        self.entries.push(entry);
        self.encoded.push(encoded);
        while self.entries.len() > HISTORY_MAX_ENTRIES
            || (self.total > HISTORY_MAX_BYTES && self.entries.len() > 1)
        {
            self.entries.remove(0);
            let old = self.encoded.remove(0);
            self.total = self.total.saturating_sub(old.len() + 1);
        }
        if self.total > HISTORY_MAX_BYTES {
            return Err(LoadError::Invalid("history exceeds size limit"));
        }
        Ok(())
    }

    fn render(&self) -> Result<Vec<u8>, LoadError> {
        if self.total > HISTORY_MAX_BYTES {
            return Err(LoadError::Invalid("history exceeds size limit"));
        }
        let mut bytes = Vec::with_capacity(self.total);
        for encoded in &self.encoded {
            bytes.extend_from_slice(encoded.as_bytes());
            bytes.push(b'\n');
        }
        Ok(bytes)
    }
}

fn read_history_file(path: &Path) -> Result<Vec<String>, LoadError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(LoadError::Missing),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(LoadError::Unsafe);
        }
        Err(error) => return Err(LoadError::Io(error)),
    };
    validate_history_metadata(&file.metadata()?)?;
    let mut bytes = Vec::new();
    file.take((HISTORY_MAX_BYTES as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > HISTORY_MAX_BYTES {
        return Err(LoadError::Invalid("file exceeds 1 MiB"));
    }
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.ends_with(b"\n") {
        return Err(LoadError::Invalid("truncated final record"));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| LoadError::Invalid("invalid UTF-8"))?;
    let mut entries = Vec::new();
    for line in text.split_terminator('\n') {
        if line.len() + 1 > HISTORY_MAX_RECORD_BYTES + 1 {
            return Err(LoadError::Invalid("record exceeds 64 KiB"));
        }
        let entry: String =
            serde_json::from_str(line).map_err(|_| LoadError::Invalid("malformed JSONL"))?;
        entries.push(entry);
        if entries.len() > HISTORY_MAX_ENTRIES {
            return Err(LoadError::Invalid("more than 1000 entries"));
        }
    }
    Ok(entries)
}

fn validate_history_metadata(metadata: &fs::Metadata) -> Result<(), LoadError> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(LoadError::Unsafe);
        }
    }
    if !metadata.is_file() {
        return Err(LoadError::Unsafe);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: `geteuid` has no preconditions and only reads the process
        // credentials; this is an audited OS leaf wrapper.
        #[allow(unsafe_code)]
        let euid = unsafe { libc::geteuid() };
        if metadata.uid() != euid {
            return Err(LoadError::Unsafe);
        }
        if metadata.nlink() != 1 {
            return Err(LoadError::Unsafe);
        }
        if metadata.mode() & 0o077 != 0 {
            return Err(LoadError::Unsafe);
        }
    }
    Ok(())
}

fn open_lock_file(path: &Path) -> Result<File, LoadError> {
    let lock_path = lock_path_for(path);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(&lock_path) {
        Ok(file) => file,
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(LoadError::Unsafe);
        }
        Err(error) => return Err(LoadError::Io(error)),
    };
    let metadata = file.metadata()?;
    validate_history_metadata(&metadata)?;
    Ok(file)
}

fn lock_path_for(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "repl_history".into());
    name.push(".lock");
    path.with_file_name(name)
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_atomic(parent: &Path, target: &Path, bytes: &[u8]) -> Result<(), LoadError> {
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(LoadError::Unsafe)?;
    let pid = std::process::id();
    let mut last_error = None;
    let mut temp_path = None;
    let mut temp_file = None;
    for _ in 0..32 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.tmp-{pid}-{counter}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        match options.open(&candidate) {
            Ok(file) => {
                temp_path = Some(candidate);
                temp_file = Some(file);
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
            }
            Err(error) => return Err(LoadError::Io(error)),
        }
    }
    let (Some(temp_path), Some(mut file)) = (temp_path, temp_file) else {
        return Err(LoadError::Io(last_error.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::AlreadyExists, "temp name exhaustion")
        })));
    };
    let result = (|| -> Result<(), LoadError> {
        validate_history_metadata(&file.metadata()?)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, target)?;
        #[cfg(unix)]
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn validate_parent(parent: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(parent).map_err(|error| {
        format!(
            "REPL_HISTORY: history directory does not exist or is inaccessible ({})",
            error.kind()
        )
    })?;
    validate_parent_metadata(&metadata)?;
    Ok(())
}

fn validate_parent_metadata(metadata: &fs::Metadata) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err("REPL_HISTORY: history directory must not be a reparse point".to_string());
        }
    }
    if metadata.file_type().is_symlink() {
        return Err("REPL_HISTORY: history directory must not be a symlink".to_string());
    }
    if !metadata.is_dir() {
        return Err("REPL_HISTORY: history parent is not a directory".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: `geteuid` has no preconditions and only reads process
        // credentials; this is an audited OS leaf wrapper.
        #[allow(unsafe_code)]
        let euid = unsafe { libc::geteuid() };
        if metadata.uid() != euid {
            return Err("REPL_HISTORY: history directory is not user-owned".to_string());
        }
        if metadata.mode() & 0o022 != 0 {
            return Err(
                "REPL_HISTORY: history directory must not be group- or world-writable".to_string(),
            );
        }
    }
    Ok(())
}

fn create_private_dirs(parent: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut current = parent;
    loop {
        match fs::symlink_metadata(current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "symlink ancestor",
                    ));
                }
                if !metadata.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "parent is not a directory",
                    ));
                }
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(current.to_path_buf());
                let Some(next) = current.parent() else {
                    break;
                };
                current = next;
            }
            Err(error) => return Err(error),
        }
    }
    for dir in missing.into_iter().rev() {
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt as _;
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        match builder.create(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let metadata = fs::symlink_metadata(parent)?;
    if validate_parent_metadata(&metadata).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsafe history directory",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_out_never_resolves_a_path() {
        let env = DirEnv::mock(DirPlatform::Linux)
            .with_var("VAEL_REPL_HISTORY", "")
            .with_var("XDG_STATE_HOME", "/state");
        assert_eq!(
            resolve_history(
                &env,
                &HistoryChoice::Explicit(PathBuf::from("explicit")),
                Path::new("/work"),
            ),
            ResolvedHistory::Disabled
        );
        assert_eq!(
            resolve_history(&env, &HistoryChoice::Disabled, Path::new("/work"),),
            ResolvedHistory::Disabled
        );
    }

    #[test]
    fn precedence_and_relative_resolution() {
        let env = DirEnv::mock(DirPlatform::Linux)
            .with_var("VAEL_REPL_HISTORY", "env/history")
            .with_var("XDG_STATE_HOME", "/state");
        assert_eq!(
            resolve_history(&env, &HistoryChoice::Default, Path::new("/work"),),
            ResolvedHistory::Explicit(PathBuf::from("/work/env/history"))
        );
        assert_eq!(
            resolve_history(
                &env,
                &HistoryChoice::Explicit(PathBuf::from("explicit.txt")),
                Path::new("/work"),
            ),
            ResolvedHistory::Explicit(PathBuf::from("/work/explicit.txt"))
        );
    }

    #[test]
    fn dirty_history_queue_is_capped_by_count_and_bytes() {
        let env = DirEnv::mock(DirPlatform::Linux);
        let mut store = HistoryStore::open(&env, &HistoryChoice::Disabled, Path::new("/work"));
        // Disabled resolution makes persistence a no-op that keeps dirty entries.
        store.persistence_enabled = true;
        for index in 0..(HISTORY_MAX_ENTRIES + 5) {
            store.record(&format!("line {index}"));
        }
        assert_eq!(store.dirty.len(), HISTORY_MAX_ENTRIES);
        assert!(store.dirty_bytes <= HISTORY_MAX_BYTES);

        let chunk = "a".repeat(32 * 1024);
        for index in 0..64 {
            store.record(&format!("{index}{chunk}"));
        }
        assert!(store.dirty.len() <= HISTORY_MAX_ENTRIES);
        assert!(store.dirty_bytes <= HISTORY_MAX_BYTES);
        assert_eq!(
            store.dirty.iter().map(|(_, length)| *length).sum::<usize>(),
            store.dirty_bytes
        );
    }

    #[test]
    fn bounded_push_dedupes_and_evicts() {
        let mut history = BoundedHistory::new();
        for index in 0..(HISTORY_MAX_ENTRIES + 5) {
            history
                .push(format!("line {index}"))
                .expect("within bounds");
        }
        assert_eq!(history.entries.len(), HISTORY_MAX_ENTRIES);
        assert_eq!(history.entries[0], "line 5");
        history.push("line 10".to_string()).expect("within bounds");
        assert_eq!(history.entries.last().map(String::as_str), Some("line 10"));
        assert_eq!(
            history
                .entries
                .iter()
                .filter(|line| *line == "line 10")
                .count(),
            1
        );
        let rendered = history.render().expect("bounded render");
        assert_eq!(rendered.len(), history.total);
        assert_eq!(
            rendered.iter().filter(|byte| **byte == b'\n').count(),
            1_000
        );
    }
}
