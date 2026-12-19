//! Independent FsFile ownership. Acquire leases on the engine thread before
//! dispatch; send only the owned lease to blocking workers. No table lock spans I/O.
#![forbid(unsafe_code)]
use super::{
    error::map_io_error,
    parity::{check_cancel, invalid, limit, validate_mode},
    *,
};
use std::{
    fs::{File, FileTimes, OpenOptions},
    io::{IsTerminal, Read, Seek as _, SeekFrom, Write},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

/// Independent of Node's fd cap.
pub const MAX_FILE_RESOURCES: usize = 256;
/// Maximum owned buffer per handle operation.
pub const MAX_HANDLE_BYTES: usize = 1024 * 1024;
static NEXT_RUNTIME: AtomicU64 = AtomicU64::new(1);

/// Opaque runtime- and generation-tagged authority. Cannot be constructed or
/// transferred to another table; no raw fd is exposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileHandleId {
    runtime: u64,
    slot: usize,
    generation: u64,
}

/// Native open flags. Default is read-only; append grants write authority.
#[derive(Clone, Copy, Debug)]
pub struct OpenHandleOptions {
    /// Read access, default true.
    pub read: bool,
    /// Write access, default false.
    pub write: bool,
    /// Append access, also grants write, default false.
    pub append: bool,
    /// Truncate on open; requires write.
    pub truncate: bool,
    /// Create missing inode; requires write/append.
    pub create: bool,
    /// Exclusive creation; incompatible with append.
    pub create_new: bool,
    /// Creation-only permissions, default 0666.
    pub mode: Option<u32>,
}
impl Default for OpenHandleOptions {
    fn default() -> Self {
        Self {
            read: true,
            write: false,
            append: false,
            truncate: false,
            create: false,
            create_new: false,
            mode: None,
        }
    }
}
struct Resource {
    file: File,
    read: bool,
    write: bool,
    locked: bool,
}
#[derive(Default)]
struct Slot {
    generation: u64,
    allocated: bool,
    busy: bool,
    closing: bool,
    resource: Option<Resource>,
}
#[derive(Default)]
struct State {
    slots: Vec<Slot>,
    shutdown: bool,
}
struct Inner {
    runtime: u64,
    state: Mutex<State>,
}
impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
/// Per-runtime bounded table, distinct from FdTable. Drop/close_all marks active
/// leases Closing; their files remain owned until work returns.
pub struct FileResourceTable {
    inner: Arc<Inner>,
}
impl Default for FileResourceTable {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for FileResourceTable {
    fn drop(&mut self) {
        self.close_all();
    }
}
impl FileResourceTable {
    /// Independent runtime authority with a 256-slot budget.
    pub fn new() -> Self {
        // Exhaustion is practically unreachable, but never recycle runtime authority.
        let runtime = NEXT_RUNTIME
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .unwrap_or(0);
        Self {
            inner: Arc::new(Inner {
                runtime,
                state: Mutex::new(State::default()),
            }),
        }
    }
    /// Reserve before any path side effects. Also available to runtime path/
    /// stream adapters so their temporary handles consume the same budget.
    pub fn reserve(&self) -> Result<FileReservation, FsError> {
        let mut state = self.inner.state();
        if state.shutdown || self.inner.runtime == 0 {
            return Err(FsError::BadResource);
        }
        let index = if let Some(i) = state
            .slots
            .iter()
            .position(|s| !s.allocated && s.generation < u64::MAX)
        {
            i
        } else {
            if state.slots.len() == MAX_FILE_RESOURCES {
                return Err(limit(MAX_FILE_RESOURCES));
            }
            state
                .slots
                .try_reserve(1)
                .map_err(|_| limit(MAX_FILE_RESOURCES))?;
            state.slots.push(Slot::default());
            state.slots.len() - 1
        };
        let slot = &mut state.slots[index];
        slot.generation += 1;
        slot.allocated = true;
        slot.busy = true;
        slot.closing = false;
        let id = FileHandleId {
            runtime: self.inner.runtime,
            slot: index,
            generation: slot.generation,
        };
        Ok(FileReservation {
            inner: self.inner.clone(),
            id,
            armed: true,
        })
    }
    /// Validates all combinations before reserving/opening. Mode only creates.
    pub fn open(
        &self,
        path: impl AsRef<Path>,
        options: OpenHandleOptions,
    ) -> Result<FileHandleId, FsError> {
        let path = path.as_ref();
        ops::validate_path(path)?;
        validate_mode(options.mode)?;
        if (!options.read && !options.write && !options.append)
            || (options.truncate && !options.write)
            || ((options.create || options.create_new) && !options.write && !options.append)
            || (options.write && options.append && options.truncate)
            || (options.create_new && options.append)
        {
            return Err(invalid("contradictory file open flags"));
        }
        let mut reservation = self.reserve()?;
        let mut open = OpenOptions::new();
        open.read(options.read)
            .write(options.write)
            .append(options.append)
            .create(options.create)
            .create_new(options.create_new);
        // Unix must not pass O_TRUNC until the opened fd is known to be a
        // regular file. Windows keeps the std truncate flag.
        #[cfg(not(unix))]
        {
            open.truncate(options.truncate);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(options.mode.unwrap_or(0o666));
            // FS-05: non-blocking open so a FIFO/special file cannot block
            // the worker before the regular-file gate runs.
            open.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
        }
        let file = ops::open_with_creation_gate(&open, path, options.create, options.create_new, 0)
            .map_err(|e| ops::map_open_file_error(path, e))?;
        #[cfg(unix)]
        ops::require_regular_then_prepare(&file, options.truncate)?;
        #[cfg(not(unix))]
        if file.metadata().map_err(map_io_error)?.is_dir() {
            return Err(map_io_error(std::io::ErrorKind::IsADirectory.into()));
        }
        {
            let mut state = self.inner.state();
            let shutdown = state.shutdown;
            let slot = &mut state.slots[reservation.id.slot];
            if shutdown || slot.closing {
                return Err(FsError::BadResource);
            }
            slot.resource = Some(Resource {
                file,
                read: options.read,
                write: options.write || options.append,
                locked: false,
            });
            slot.busy = false;
        }
        reservation.armed = false;
        Ok(reservation.id)
    }
    /// Checked-mode [`Self::open`]: validates identically, but the file
    /// comes from the handle-relative no-follow opener (see
    /// [`super::checked::open_checked_nofollow`]) so no symlink at any
    /// component can redirect the open after the caller's path check.
    /// Truncation still happens only after the opened handle passes the
    /// regular-file gate.
    pub fn open_checked_nofollow(
        &self,
        path: impl AsRef<Path>,
        options: OpenHandleOptions,
    ) -> Result<FileHandleId, FsError> {
        let path = path.as_ref();
        ops::validate_path(path)?;
        validate_mode(options.mode)?;
        if (!options.read && !options.write && !options.append)
            || (options.truncate && !options.write)
            || ((options.create || options.create_new) && !options.write && !options.append)
            || (options.write && options.append && options.truncate)
            || (options.create_new && options.append)
        {
            return Err(invalid("contradictory file open flags"));
        }
        let mut reservation = self.reserve()?;
        let checked = super::checked::CheckedOpenOptions {
            read: options.read,
            write: options.write,
            append: options.append,
            create: options.create,
            create_new: options.create_new,
            nonblock: cfg!(unix),
            mode: options.mode,
            ..super::checked::CheckedOpenOptions::default()
        };
        let _gate = if options.create || options.create_new {
            Some(super::creation_gate())
        } else {
            None
        };
        let file = super::checked::open_checked_nofollow(path, &checked)?;
        drop(_gate);
        #[cfg(unix)]
        ops::require_regular_then_prepare(&file, options.truncate)?;
        #[cfg(not(unix))]
        {
            if options.truncate && !file.metadata().map_err(map_io_error)?.is_dir() {
                file.set_len(0).map_err(map_io_error)?;
            }
            if file.metadata().map_err(map_io_error)?.is_dir() {
                return Err(map_io_error(std::io::ErrorKind::IsADirectory.into()));
            }
        }
        {
            let mut state = self.inner.state();
            let shutdown = state.shutdown;
            let slot = &mut state.slots[reservation.id.slot];
            if shutdown || slot.closing {
                return Err(FsError::BadResource);
            }
            slot.resource = Some(Resource {
                file,
                read: options.read,
                write: options.write || options.append,
                locked: false,
            });
            slot.busy = false;
        }
        reservation.armed = false;
        Ok(reservation.id)
    }
    /// Creates/truncates writable file, matching createSync.
    pub fn create(&self, path: impl AsRef<Path>) -> Result<FileHandleId, FsError> {
        self.open(
            path,
            OpenHandleOptions {
                read: false,
                write: true,
                create: true,
                truncate: true,
                ..Default::default()
            },
        )
    }
    /// Acquire before scheduling. Busy/Closing/stale/foreign => BAD_RESOURCE.
    pub fn acquire(&self, id: FileHandleId) -> Result<FileLease, FsError> {
        let mut state = self.inner.state();
        if state.shutdown || id.runtime != self.inner.runtime {
            return Err(FsError::BadResource);
        }
        let slot = state.slots.get_mut(id.slot).ok_or(FsError::BadResource)?;
        if slot.generation != id.generation || slot.busy || slot.closing {
            return Err(FsError::BadResource);
        }
        let resource = slot.resource.take().ok_or(FsError::BadResource)?;
        slot.busy = true;
        Ok(FileLease {
            inner: self.inner.clone(),
            id,
            resource: Some(resource),
        })
    }
    /// Idempotent for closed tokens, but a busy close refuses without cancelling.
    pub fn close(&self, id: FileHandleId) -> Result<(), FsError> {
        let resource = {
            let mut state = self.inner.state();
            if id.runtime != self.inner.runtime {
                return Err(FsError::BadResource);
            }
            let slot = state.slots.get_mut(id.slot).ok_or(FsError::BadResource)?;
            if id.generation < slot.generation {
                return Ok(());
            }
            if id.generation != slot.generation {
                return Err(FsError::BadResource);
            }
            if slot.busy {
                return Err(FsError::BadResource);
            }
            slot.allocated = false;
            slot.closing = true;
            slot.resource.take()
        };
        drop(resource);
        Ok(())
    }
    /// Finalizer: unlike explicit close, defer teardown of an active lease.
    pub fn finalize(&self, id: FileHandleId) -> Result<(), FsError> {
        let resource = {
            let mut state = self.inner.state();
            if id.runtime != self.inner.runtime {
                return Err(FsError::BadResource);
            }
            let slot = state.slots.get_mut(id.slot).ok_or(FsError::BadResource)?;
            if slot.generation != id.generation {
                return Ok(());
            }
            slot.closing = true;
            if !slot.busy {
                slot.allocated = false;
            }
            slot.resource.take()
        };
        drop(resource);
        Ok(())
    }
    /// Permanently shut down; active work retains its file, no token reuse.
    pub fn close_all(&self) {
        let resources = {
            let mut state = self.inner.state();
            state.shutdown = true;
            state
                .slots
                .iter_mut()
                .filter_map(|slot| {
                    slot.closing = true;
                    if !slot.busy {
                        slot.allocated = false;
                    }
                    slot.resource.take()
                })
                .collect::<Vec<_>>()
        };
        drop(resources);
    }
    /// Live and in-flight reservations, including Closing leases.
    pub fn len(&self) -> usize {
        self.inner
            .state()
            .slots
            .iter()
            .filter(|s| s.allocated)
            .count()
    }
    /// No live resources, Closing leases or reservations remain.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Read <=1 MiB; None is EOF, Some(empty) is a zero-length read.
    pub fn read(&self, id: FileHandleId, max_len: usize) -> Result<Option<Vec<u8>>, FsError> {
        self.acquire(id)?.read(max_len)
    }
    /// Partial write count for an input <=1 MiB.
    pub fn write(&self, id: FileHandleId, bytes: &[u8]) -> Result<usize, FsError> {
        self.acquire(id)?.write(bytes)
    }
    /// Moves the shared cursor to an absolute byte offset.
    pub fn seek(&self, id: FileHandleId, position: u64) -> Result<u64, FsError> {
        self.acquire(id)?.seek(position)
    }
    /// Positional read without moving the shared cursor.
    pub fn read_at(
        &self,
        id: FileHandleId,
        max_len: usize,
        position: u64,
    ) -> Result<Option<Vec<u8>>, FsError> {
        self.acquire(id)?.read_at(max_len, position)
    }
    /// Snapshot the open inode, even after rename/unlink.
    pub fn stat(&self, id: FileHandleId) -> Result<FsFileInfo, FsError> {
        self.acquire(id)?.stat()
    }
    /// Flush data and metadata.
    pub fn sync(&self, id: FileHandleId) -> Result<(), FsError> {
        self.acquire(id)?.sync()
    }
    /// Internal path-stream adapter capability: apply a validated mode to the
    /// opened writable inode, including existing files. Not an FsFile JS method.
    pub fn set_mode(&self, id: FileHandleId, mode: u32) -> Result<(), FsError> {
        self.acquire(id)?.set_mode(mode)
    }
    /// Flush data without requiring unrelated metadata.
    pub fn sync_data(&self, id: FileHandleId) -> Result<(), FsError> {
        self.acquire(id)?.sync_data()
    }
    /// Write-access length change; length must be a nonnegative safe integer.
    pub fn truncate(&self, id: FileHandleId, len: u64) -> Result<(), FsError> {
        self.acquire(id)?.truncate(len)
    }
    /// Set finite access/modification epoch seconds, absolute <=1e11.
    pub fn utime(&self, id: FileHandleId, atime_secs: f64, mtime_secs: f64) -> Result<(), FsError> {
        self.acquire(id)?.utime(atime_secs, mtime_secs)
    }
    /// Synchronous advisory lock; may block. Reacquire is BAD_RESOURCE.
    pub fn lock(&self, id: FileHandleId, exclusive: bool) -> Result<(), FsError> {
        self.acquire(id)?.lock(exclusive)
    }
    /// Release advisory lock; idle unlock no-ops on supported filesystems.
    pub fn unlock(&self, id: FileHandleId) -> Result<(), FsError> {
        self.acquire(id)?.unlock()
    }
    /// Native terminal detection.
    pub fn is_terminal(&self, id: FileHandleId) -> Result<bool, FsError> {
        self.acquire(id)?.is_terminal()
    }
    /// Validate live idle resource, then refuse UNSUPPORTED.
    pub fn set_raw(&self, id: FileHandleId) -> Result<(), FsError> {
        self.acquire(id)?.set_raw()
    }
}
fn read_file_at(file: &mut File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt as _;
        file.read_at(buffer, offset)
    }
    #[cfg(windows)]
    {
        // This module forbids unsafe, so a Win32 OVERLAPPED read cannot live
        // here. `seek_read` is positional on the std API but moves the shared
        // cursor; save it, read, and propagate a failed restore instead of
        // swallowing it in Drop.
        use std::io::{Seek, SeekFrom};
        use std::os::windows::fs::FileExt as _;
        let position = file.stream_position()?;
        let read = file.seek_read(buffer, offset);
        let restored = file.seek(SeekFrom::Start(position));
        match (read, restored) {
            (Ok(n), Ok(_)) => Ok(n),
            (Err(read_err), Err(restore_err)) => Err(std::io::Error::other(format!(
                "read failed ({read_err}); cursor restore also failed ({restore_err})"
            ))),
            (Err(err), _) => Err(err),
            (Ok(_), Err(err)) => Err(err),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, buffer, offset);
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// RAII budget for a path/stream temporary native handle; drop after closing it.
pub struct FileReservation {
    inner: Arc<Inner>,
    id: FileHandleId,
    armed: bool,
}
impl Drop for FileReservation {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self.inner.state();
            let slot = &mut state.slots[self.id.slot];
            slot.allocated = false;
            slot.busy = false;
        }
    }
}
/// Exclusive, Send operation lease. Drop restores the idle file unless closing.
/// Methods operate on owned native state without holding the table mutex.
pub struct FileLease {
    inner: Arc<Inner>,
    id: FileHandleId,
    resource: Option<Resource>,
}
impl Drop for FileLease {
    fn drop(&mut self) {
        let resource = {
            let mut state = self.inner.state();
            let shutdown = state.shutdown;
            let slot = &mut state.slots[self.id.slot];
            slot.busy = false;
            if shutdown || slot.closing {
                slot.allocated = false;
                self.resource.take()
            } else {
                slot.resource = self.resource.take();
                None
            }
        };
        drop(resource);
    }
}
impl FileLease {
    fn resource(&self) -> Result<&Resource, FsError> {
        {
            let state = self.inner.state();
            if state.shutdown || state.slots[self.id.slot].closing {
                return Err(FsError::BadResource);
            }
        }
        self.resource.as_ref().ok_or(FsError::BadResource)
    }
    fn resource_mut(&mut self) -> Result<&mut Resource, FsError> {
        {
            let state = self.inner.state();
            if state.shutdown || state.slots[self.id.slot].closing {
                return Err(FsError::BadResource);
            }
        }
        self.resource.as_mut().ok_or(FsError::BadResource)
    }
    /// Some(empty) for zero length, None only on EOF for a nonempty buffer.
    pub fn read(&mut self, max_len: usize) -> Result<Option<Vec<u8>>, FsError> {
        let r = self.resource()?;
        if !r.read {
            return Err(FsError::BadResource);
        }
        if max_len > MAX_HANDLE_BYTES {
            return Err(limit(MAX_HANDLE_BYTES));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(max_len)
            .map_err(|_| limit(MAX_HANDLE_BYTES))?;
        if max_len == 0 {
            return Ok(Some(bytes));
        }
        // FS-04: stage through a stack buffer instead of zero-filling
        // `max_len` heap bytes before a read that may return only a few
        // bytes (`read_buf` is unstable in this toolchain). A short read
        // ends the operation, mirroring a single logical read.
        let mut scratch = [0u8; 8192];
        while bytes.len() < max_len {
            let want = scratch.len().min(max_len - bytes.len());
            let n = (&r.file).read(&mut scratch[..want]).map_err(map_io_error)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&scratch[..n]);
            if n < want {
                break;
            }
        }
        if bytes.is_empty() {
            return Ok(None);
        }
        Ok(Some(bytes))
    }
    /// Moves the shared file cursor to an absolute byte offset (FS-15).
    pub fn seek(&mut self, position: u64) -> Result<u64, FsError> {
        if position > 9_007_199_254_740_991 {
            return Err(invalid("position exceeds safe integer"));
        }
        let r = self.resource()?;
        (&r.file)
            .seek(SeekFrom::Start(position))
            .map_err(map_io_error)
    }
    /// Positional read that never changes the cursor (FS-15).
    ///
    /// Some(empty) for zero length; None at EOF for a nonempty request.
    pub fn read_at(&mut self, max_len: usize, position: u64) -> Result<Option<Vec<u8>>, FsError> {
        let r = self.resource_mut()?;
        if !r.read {
            return Err(FsError::BadResource);
        }
        if max_len > MAX_HANDLE_BYTES {
            return Err(limit(MAX_HANDLE_BYTES));
        }
        if max_len == 0 {
            return Ok(Some(Vec::new()));
        }
        if position > 9_007_199_254_740_991 {
            return Err(invalid("position exceeds safe integer"));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(max_len)
            .map_err(|_| limit(MAX_HANDLE_BYTES))?;
        let mut scratch = [0u8; 8192];
        let mut offset = position;
        while bytes.len() < max_len {
            let want = scratch.len().min(max_len - bytes.len());
            let n =
                read_file_at(&mut r.file, &mut scratch[..want], offset).map_err(map_io_error)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&scratch[..n]);
            offset = offset.saturating_add(n as u64);
            if n < want {
                break;
            }
        }
        Ok((!bytes.is_empty()).then_some(bytes))
    }
    /// Partial write count; caller loops. Input must already be snapshotted.
    pub fn write(&mut self, bytes: &[u8]) -> Result<usize, FsError> {
        let r = self.resource()?;
        if !r.write {
            return Err(FsError::BadResource);
        }
        if bytes.len() > MAX_HANDLE_BYTES {
            return Err(limit(MAX_HANDLE_BYTES));
        }
        (&r.file).write(bytes).map_err(map_io_error)
    }
    /// Snapshot native metadata from the opened inode.
    pub fn stat(&self) -> Result<FsFileInfo, FsError> {
        let file = &self.resource()?.file;
        let info = fstat_rich(file)?;
        // Volume serial from the already-open handle. Do not reopen by path:
        // the inode may have been renamed or unlinked.
        #[cfg(windows)]
        let info = {
            let mut info = info;
            if let Some((dev, _ino)) = super::ops::windows_file_identity(file) {
                info.dev = dev;
            }
            info
        };
        Ok(info)
    }
    /// Flush data and metadata.
    pub fn sync(&self) -> Result<(), FsError> {
        self.resource()?.file.sync_all().map_err(map_io_error)
    }
    /// Path-stream adapter mode application on the handle, never a second
    /// pathname chmod. Requires write access; mode must be <=07777.
    pub fn set_mode(&self, mode: u32) -> Result<(), FsError> {
        let r = self.resource()?;
        if !r.write {
            return Err(FsError::BadResource);
        }
        validate_mode(Some(mode))?;
        super::parity::set_mode(&r.file, mode)
    }
    /// Flush data without requiring unrelated metadata.
    pub fn sync_data(&self) -> Result<(), FsError> {
        self.resource()?.file.sync_data().map_err(map_io_error)
    }
    /// Write-access length change, rejecting lengths beyond JS-safe integer.
    pub fn truncate(&self, len: u64) -> Result<(), FsError> {
        let r = self.resource()?;
        if !r.write {
            return Err(FsError::BadResource);
        }
        if len > 9_007_199_254_740_991 {
            return Err(invalid("length exceeds safe integer"));
        }
        r.file.set_len(len).map_err(map_io_error)
    }
    /// Native access/modification epoch seconds, finite and absolute <=1e11.
    pub fn utime(&self, atime_secs: f64, mtime_secs: f64) -> Result<(), FsError> {
        let r = self.resource()?;
        let times = FileTimes::new()
            .set_accessed(ops::system_time_from_unix_secs(atime_secs)?)
            .set_modified(ops::system_time_from_unix_secs(mtime_secs)?);
        r.file.set_times(times).map_err(map_io_error)
    }
    /// Synchronous locks may block. Reacquiring an owned lock is BAD_RESOURCE.
    pub fn lock(&mut self, exclusive: bool) -> Result<(), FsError> {
        let r = self.resource()?;
        if r.locked {
            return Err(FsError::BadResource);
        }
        if exclusive {
            r.file.lock()
        } else {
            r.file.lock_shared()
        }
        .map_err(map_io_error)?;
        self.resource.as_mut().ok_or(FsError::BadResource)?.locked = true;
        Ok(())
    }
    /// Worker-side cancellable lock polling, <=50ms between cancellation checks.
    /// Shutdown/finalization is observed on every retry.
    pub fn lock_cancellable(
        &mut self,
        exclusive: bool,
        cancel: &AtomicBool,
    ) -> Result<(), FsError> {
        loop {
            check_cancel(Some(cancel))?;
            let r = self.resource()?;
            if r.locked {
                return Err(FsError::BadResource);
            }
            let result = if exclusive {
                r.file.try_lock()
            } else {
                r.file.try_lock_shared()
            };
            match result {
                Ok(()) => {
                    // Observe shutdown/cancellation even when it raced the
                    // successful try_lock; do not strand a lock on an idle file.
                    if let Err(error) =
                        check_cancel(Some(cancel)).and_then(|()| self.resource().map(|_| ()))
                    {
                        if let Some(resource) = self.resource.as_ref() {
                            let _ = resource.file.unlock();
                        }
                        return Err(error);
                    }
                    self.resource.as_mut().ok_or(FsError::BadResource)?.locked = true;
                    return Ok(());
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(25))
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(map_io_error(e)),
            }
        }
    }
    /// Idle unlock is a no-op on supported native filesystems.
    pub fn unlock(&mut self) -> Result<(), FsError> {
        let r = self.resource()?;
        // Call even when idle so unsupported filesystems still report capability.
        match r.file.unlock() {
            Ok(()) => {}
            #[cfg(windows)]
            Err(err)
                if !r.locked
                    && err.raw_os_error()
                        == Some(windows_sys::Win32::Foundation::ERROR_NOT_LOCKED as i32) => {}
            Err(err) => return Err(map_io_error(err)),
        }
        self.resource.as_mut().ok_or(FsError::BadResource)?.locked = false;
        Ok(())
    }
    /// Native terminal detection after live-state validation.
    pub fn is_terminal(&self) -> Result<bool, FsError> {
        Ok(self.resource()?.file.is_terminal())
    }
    /// Live-state validation followed by UNSUPPORTED.
    pub fn set_raw(&self) -> Result<(), FsError> {
        self.resource()?;
        Err(FsError::unsupported("raw terminal mode"))
    }
}
