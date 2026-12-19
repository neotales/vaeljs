//! Native parity primitives. Partial copy/write results may remain after error.
#![forbid(unsafe_code)]
use super::{
    error::{map_getrandom_error, map_io_error},
    ops::validate_path,
    *,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// Additive write options; mode applies to the opened handle, even if existing.
#[derive(Clone, Copy, Debug)]
pub struct WriteFileOptions {
    /// Create missing destination (default true).
    pub create: bool,
    /// Exclusive creation, regardless of create.
    pub create_new: bool,
    /// Append instead of truncating; conflicts with create_new.
    pub append: bool,
    /// Permission bits 0..07777; Windows readonly hint.
    pub mode: Option<u32>,
    /// Maximum encoded bytes, None means unlimited.
    pub max_bytes: Option<u64>,
}
impl Default for WriteFileOptions {
    fn default() -> Self {
        Self {
            create: true,
            create_new: false,
            append: false,
            mode: None,
            max_bytes: None,
        }
    }
}
/// Additive atomic options. Default private mode is 0600.
#[derive(Clone, Copy, Debug)]
pub struct AtomicFileOptions {
    /// Sync data and best-effort parent directory (default true).
    pub sync: bool,
    /// Replace terminal entry (default true).
    pub overwrite: bool,
    /// New inode permissions, default 0600.
    pub mode: Option<u32>,
}
impl Default for AtomicFileOptions {
    fn default() -> Self {
        Self {
            sync: true,
            overwrite: true,
            mode: None,
        }
    }
}
/// High-level copy never follows source links.
#[derive(Clone, Copy, Debug, Default)]
pub struct CopyTreeOptions {
    /// Merge directories and replace conflicting entries (default false).
    pub overwrite: bool,
    /// Preserve native access/modification times or fail unsupported.
    pub preserve_timestamps: bool,
}
/// High-level move defaults to atomic no-clobber publication.
#[derive(Clone, Copy, Debug, Default)]
pub struct MoveOptions {
    /// Replace destination no-follow (default false).
    pub overwrite: bool,
}
/// Persistent caller-owned random temporary entry.
#[derive(Clone, Debug, Default)]
pub struct MakeTempOptions {
    /// Existing parent; None selects OS temp directory.
    pub dir: Option<PathBuf>,
    /// Literal separator-free prefix.
    pub prefix: String,
    /// Literal separator-free suffix.
    pub suffix: String,
}

pub(crate) fn invalid(reason: &'static str) -> FsError {
    FsError::InvalidArgument { reason }
}
pub(crate) fn limit(limit: usize) -> FsError {
    FsError::TooLarge {
        limit: limit as u64,
        actual: None,
    }
}
pub(crate) fn path_string(path: &Path) -> Result<String, FsError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(FsError::InvalidUtf8 {
            reason: "output path is not UTF-8",
        })
}
pub(crate) fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), FsError> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        Err(FsError::Aborted)
    } else {
        Ok(())
    }
}
pub(crate) fn validate_mode(mode: Option<u32>) -> Result<(), FsError> {
    if mode.is_some_and(|m| m > 0o7777) {
        Err(invalid("mode exceeds 07777"))
    } else {
        Ok(())
    }
}
pub(crate) fn set_mode(file: &File, mode: u32) -> Result<(), FsError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(map_io_error)
    }
    #[cfg(not(unix))]
    {
        let mut permissions = file.metadata().map_err(map_io_error)?.permissions();
        permissions.set_readonly(mode & 0o200 == 0);
        file.set_permissions(permissions).map_err(map_io_error)
    }
}
/// No-follow removal, retaining the legacy hardened policy.
pub fn rm(path: impl AsRef<Path>, options: RemoveOptions) -> Result<(), FsError> {
    remove(path, options)
}
/// Create directories; mode affects creation only.
pub fn mkdir_with_mode(
    path: impl AsRef<Path>,
    recursive: bool,
    mode: Option<u32>,
) -> Result<(), FsError> {
    validate_path(path.as_ref())?;
    validate_mode(mode)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(mode.unwrap_or(0o777));
    }
    let _gate = creation_gate();
    builder.create(path).map_err(map_io_error)
}
/// Bounded 64 KiB read loop with fallible growth and an extra-byte limit probe.
///
/// Synchronous callers pass `allow_fifo = false`. A FIFO, socket, or device is
/// rejected after a non-blocking open and never blocks the caller.
pub fn read_file_cancellable(
    path: impl AsRef<Path>,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<u8>, FsError> {
    read_file_cancellable_with_budget(path, options, cancel, false, |_| Ok(()))
}

/// Like [`read_file_cancellable`], reporting each growth of the result buffer's
/// allocated capacity to `on_bytes` before the bytes are retained.
///
/// `on_bytes` is charged the `Vec` capacity delta, not the logical chunk
/// length, so a doubling buffer cannot slip past a shared staging cap.
/// `allow_fifo` is for a worker-side read: a FIFO is waited on with short
/// cancellation-checked slices. Directories, sockets, and device nodes are
/// still rejected before any wait. A writerless FIFO returns EOF after a
/// 500 ms startup grace on every Unix target, so it cannot occupy a worker
/// forever. On Linux, a writer that already opened and closed is immediate
/// EOF (`POLLHUP`), including a zero-byte close.
///
/// This does not take a caller permit. [`read_file_cancellable_with_fifo_guard`]
/// is the same read with a guard acquired from the opened descriptor.
pub fn read_file_cancellable_with_budget<F>(
    path: impl AsRef<Path>,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
    allow_fifo: bool,
    on_bytes: F,
) -> Result<Vec<u8>, FsError>
where
    F: FnMut(usize) -> Result<(), FsError>,
{
    read_file_cancellable_with_fifo_guard(path, options, cancel, allow_fifo, || Ok(()), on_bytes)
}

/// Checked-mode [`read_file_cancellable_with_budget`]: same budget,
/// cancellation, and FIFO semantics, but the descriptor comes from a
/// handle-relative no-follow open (see
/// [`super::checked::open_checked_nofollow`]) so no symlink at any
/// component can redirect the read after the caller's path check.
pub fn read_file_checked_nofollow_cancellable<F>(
    path: impl AsRef<Path>,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
    allow_fifo: bool,
    on_bytes: F,
) -> Result<Vec<u8>, FsError>
where
    F: FnMut(usize) -> Result<(), FsError>,
{
    read_file_checked_nofollow_cancellable_with_fifo_guard(
        path,
        options,
        cancel,
        allow_fifo,
        || Ok(()),
        on_bytes,
    )
}

/// Checked-mode [`read_file_cancellable_with_fifo_guard`]; see
/// [`read_file_checked_nofollow_cancellable`].
pub fn read_file_checked_nofollow_cancellable_with_fifo_guard<G, F, B>(
    path: impl AsRef<Path>,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
    allow_fifo: bool,
    on_fifo: F,
    mut on_bytes: B,
) -> Result<Vec<u8>, FsError>
where
    F: FnOnce() -> Result<G, FsError>,
    B: FnMut(usize) -> Result<(), FsError>,
{
    let path = path.as_ref();
    validate_path(path)?;
    check_cancel(cancel)?;
    let mut file = super::checked::open_checked_nofollow(
        path,
        &super::checked::CheckedOpenOptions {
            read: true,
            nonblock: cfg!(unix),
            ..super::checked::CheckedOpenOptions::default()
        },
    )?;
    check_cancel(cancel)?;
    let meta = file.metadata().map_err(map_io_error)?;
    if meta.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        });
    }
    #[cfg(unix)]
    let fifo = ops::is_fifo(&meta);
    #[cfg(not(unix))]
    let fifo = false;
    if fifo {
        if !allow_fifo {
            return Err(FsError::InvalidArgument {
                reason: "target path must be a regular file",
            });
        }
    } else if !meta.is_file() {
        return Err(FsError::InvalidArgument {
            reason: "target path must be a regular file",
        });
    }
    if options
        .max_bytes
        .is_some_and(|max| meta.is_file() && meta.len() > max)
    {
        return Err(FsError::TooLarge {
            limit: options.max_bytes.unwrap(),
            actual: Some(meta.len()),
        });
    }
    if fifo {
        #[cfg(unix)]
        {
            let _fifo_guard = on_fifo()?;
            return read_fifo_cancellable(&mut file, options, cancel, &mut on_bytes);
        }
        #[cfg(not(unix))]
        {
            let _ = on_fifo;
            return Err(FsError::InvalidArgument {
                reason: "target path must be a regular file",
            });
        }
    }
    ops::clear_nonblock(&file)?;
    read_regular_cancellable(&mut file, options, cancel, &mut on_bytes)
}

/// Like [`read_file_cancellable_with_budget`], acquiring `on_fifo`'s guard only
/// after the opened descriptor's own metadata confirms a FIFO.
///
/// `on_fifo` runs after `open` with `O_NONBLOCK` and `fstat`, and only when
/// that descriptor is a FIFO and `allow_fifo` is true. The returned guard is
/// held until the cancellable FIFO read returns, including cancellation and
/// error. A path `stat` before `open` is not consulted, so a symlink swap
/// cannot take a permit for a regular file or skip it for a FIFO. Directories,
/// sockets, and device nodes are still rejected before `on_fifo`.
pub fn read_file_cancellable_with_fifo_guard<G, F, B>(
    path: impl AsRef<Path>,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
    allow_fifo: bool,
    on_fifo: F,
    mut on_bytes: B,
) -> Result<Vec<u8>, FsError>
where
    F: FnOnce() -> Result<G, FsError>,
    B: FnMut(usize) -> Result<(), FsError>,
{
    validate_path(path.as_ref())?;
    check_cancel(cancel)?;
    // Non-blocking open so a writerless FIFO or a device cannot block `open`.
    let mut open_opts = fs::OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open_opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let mut file = open_opts
        .open(path.as_ref())
        .map_err(|e| ops::map_open_file_error(path.as_ref(), e))?;
    check_cancel(cancel)?;
    let meta = file.metadata().map_err(map_io_error)?;
    if meta.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        });
    }
    #[cfg(unix)]
    let fifo = ops::is_fifo(&meta);
    #[cfg(not(unix))]
    let fifo = false;
    if fifo {
        if !allow_fifo {
            return Err(FsError::InvalidArgument {
                reason: "target path must be a regular file",
            });
        }
    } else if !meta.is_file() {
        // Sockets and character/block devices are refused before any read.
        return Err(FsError::InvalidArgument {
            reason: "target path must be a regular file",
        });
    }
    if options
        .max_bytes
        .is_some_and(|max| meta.is_file() && meta.len() > max)
    {
        return Err(FsError::TooLarge {
            limit: options.max_bytes.unwrap(),
            actual: Some(meta.len()),
        });
    }
    if fifo {
        #[cfg(unix)]
        {
            // Permit follows this descriptor's fstat, not a path stat.
            let _fifo_guard = on_fifo()?;
            return read_fifo_cancellable(&mut file, options, cancel, &mut on_bytes);
        }
        #[cfg(not(unix))]
        {
            let _ = on_fifo;
            let _ = (file, options, cancel, on_bytes);
            return Err(FsError::InvalidArgument {
                reason: "target path must be a regular file",
            });
        }
    }
    ops::clear_nonblock(&file)?;
    read_regular_cancellable(&mut file, options, cancel, &mut on_bytes)
}

fn read_limit(options: ReadOptions, len: usize) -> usize {
    let remaining = options
        .max_bytes
        .map_or(u64::MAX, |max| max.saturating_sub(len as u64));
    let count = 65536.min(remaining.saturating_add(1) as usize);
    if count == 0 { 65536 } else { count }
}

fn charge_and_append<F>(
    result: &mut Vec<u8>,
    charged_cap: &mut usize,
    chunk: &[u8],
    on_bytes: &mut F,
) -> Result<(), FsError>
where
    F: FnMut(usize) -> Result<(), FsError>,
{
    // Charge the logical capacity before any allocation so a budget rejection
    // does not leave a new buffer behind. `try_reserve_exact` may still round
    // up; that slack is charged or released before the bytes are retained.
    let needed_cap = result
        .len()
        .checked_add(chunk.len())
        .ok_or_else(|| limit(usize::MAX))?;
    if needed_cap > *charged_cap {
        on_bytes(needed_cap - *charged_cap)?;
        *charged_cap = needed_cap;
    }
    result
        .try_reserve_exact(chunk.len())
        .map_err(|_| limit(usize::MAX))?;
    if result.capacity() > *charged_cap {
        let extra = result.capacity() - *charged_cap;
        if let Err(error) = on_bytes(extra) {
            result.shrink_to(*charged_cap);
            if result.capacity() > *charged_cap || !matches!(error, FsError::TooLarge { .. }) {
                return Err(error);
            }
        } else {
            *charged_cap = result.capacity();
        }
    }
    result.extend_from_slice(chunk);
    Ok(())
}

fn take_chunk(
    options: ReadOptions,
    result: &mut Vec<u8>,
    charged_cap: &mut usize,
    scratch: &mut [u8],
    n: usize,
    on_bytes: &mut impl FnMut(usize) -> Result<(), FsError>,
) -> Result<(), FsError> {
    if options
        .max_bytes
        .is_some_and(|max| (result.len() as u64).saturating_add(n as u64) > max)
    {
        return Err(FsError::TooLarge {
            limit: options.max_bytes.unwrap(),
            actual: None,
        });
    }
    charge_and_append(result, charged_cap, &scratch[..n], on_bytes)
}

fn read_regular_cancellable<F>(
    file: &mut File,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
    on_bytes: &mut F,
) -> Result<Vec<u8>, FsError>
where
    F: FnMut(usize) -> Result<(), FsError>,
{
    let mut result = Vec::new();
    let mut charged_cap = 0usize;
    let mut scratch = [0u8; 65536];
    loop {
        check_cancel(cancel)?;
        let count = read_limit(options, result.len());
        let n = file.read(&mut scratch[..count]).map_err(map_io_error)?;
        if n == 0 {
            break;
        }
        take_chunk(
            options,
            &mut result,
            &mut charged_cap,
            &mut scratch,
            n,
            on_bytes,
        )?;
    }
    check_cancel(cancel)?;
    Ok(result)
}

/// Cancellable FIFO read. `O_RDONLY|O_NONBLOCK` does not block in `open`.
///
/// POSIX.1-2008 non-blocking FIFO `read(2)`:
/// - `n > 0`: bytes arrived; a writer has connected.
/// - `WouldBlock`: a writer is open and the buffer is empty. The startup grace
///   does not apply, so a slow connected writer is kept until data, EOF, or
///   cancellation. `Timeout` loops. `Hangup`, or readable with hangup, drains
///   and returns — a `WouldBlock` plus hangup is never slept through.
/// - `0`: no writer currently has the FIFO open. A previously seen writer is
///   EOF. Otherwise the loop waits in 25 ms cancellation-checked slices for
///   at most 500 ms, then returns EOF, whether `poll` reported `Timeout` or
///   `POLLHUP`. On Linux, `POLLHUP` inside that window means a writer already
///   opened and closed (even with zero bytes) and is immediate EOF.
#[cfg(unix)]
fn read_fifo_cancellable<F>(
    file: &mut File,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
    on_bytes: &mut F,
) -> Result<Vec<u8>, FsError>
where
    F: FnMut(usize) -> Result<(), FsError>,
{
    let mut result = Vec::new();
    let mut charged_cap = 0usize;
    let mut scratch = [0u8; 65536];
    let started = std::time::Instant::now();
    let mut saw_writer = false;
    loop {
        check_cancel(cancel)?;
        match read_fifo_chunk(file, &mut scratch, options, result.len())? {
            Some(0) => {
                // No writer currently has the FIFO open.
                if saw_writer {
                    break;
                }
                #[cfg(target_os = "linux")]
                {
                    // Linux withholds `POLLHUP` until a writer has opened and
                    // closed. A writerless FIFO stays in the startup grace.
                    match ops::poll_read(file, std::time::Duration::ZERO).map_err(map_io_error)? {
                        ops::PollIn::Hangup | ops::PollIn::Readable { hangup: true } => {
                            drain_fifo(
                                file,
                                options,
                                cancel,
                                &mut result,
                                &mut charged_cap,
                                &mut scratch,
                                on_bytes,
                            )?;
                            break;
                        }
                        ops::PollIn::Timeout | ops::PollIn::Readable { hangup: false } => {}
                    }
                }
                if fifo_startup_grace_elapsed(started) {
                    break;
                }
                wait_cancel_slice(cancel, std::time::Duration::from_millis(25))?;
            }
            Some(n) => {
                saw_writer = true;
                take_chunk(
                    options,
                    &mut result,
                    &mut charged_cap,
                    &mut scratch,
                    n,
                    on_bytes,
                )?;
            }
            None => {
                // `WouldBlock`: at least one writer is open and the buffer is empty.
                saw_writer = true;
                match ops::poll_read(file, std::time::Duration::from_millis(25))
                    .map_err(map_io_error)?
                {
                    ops::PollIn::Timeout => {}
                    ops::PollIn::Hangup | ops::PollIn::Readable { hangup: true } => {
                        drain_fifo(
                            file,
                            options,
                            cancel,
                            &mut result,
                            &mut charged_cap,
                            &mut scratch,
                            on_bytes,
                        )?;
                        break;
                    }
                    ops::PollIn::Readable { hangup: false } => {}
                }
            }
        }
    }
    check_cancel(cancel)?;
    Ok(result)
}

/// Appends every currently readable FIFO byte. `Ok(false)` means the read was
/// empty or would block, so the caller must decide EOF. Cancellation is checked
/// before each read and before returning so a hangup drain cannot outrun `cancel`.
#[cfg(unix)]
fn drain_fifo<F>(
    file: &mut File,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
    result: &mut Vec<u8>,
    charged_cap: &mut usize,
    scratch: &mut [u8],
    on_bytes: &mut F,
) -> Result<bool, FsError>
where
    F: FnMut(usize) -> Result<(), FsError>,
{
    let mut drained = false;
    loop {
        check_cancel(cancel)?;
        match read_fifo_chunk(file, scratch, options, result.len())? {
            Some(n) if n > 0 => {
                drained = true;
                take_chunk(options, result, charged_cap, scratch, n, on_bytes)?;
            }
            _ => {
                check_cancel(cancel)?;
                return Ok(drained);
            }
        }
    }
}

#[cfg(unix)]
fn fifo_startup_grace_elapsed(started: std::time::Instant) -> bool {
    started.elapsed() >= std::time::Duration::from_millis(500)
}

/// Sleeps `total` in cancellation-checked slices so a writerless wait cannot
/// run ahead of `cancel`.
#[cfg(unix)]
fn wait_cancel_slice(
    cancel: Option<&AtomicBool>,
    total: std::time::Duration,
) -> Result<(), FsError> {
    let step = std::time::Duration::from_millis(25);
    let started = std::time::Instant::now();
    while started.elapsed() < total {
        check_cancel(cancel)?;
        let remaining = total.saturating_sub(started.elapsed());
        std::thread::sleep(remaining.min(step));
    }
    check_cancel(cancel)
}

/// `Ok(None)` is `EAGAIN`. `Ok(Some(0))` is a zero-length read. The caller
/// decides whether that is EOF.
#[cfg(unix)]
fn read_fifo_chunk(
    file: &mut File,
    scratch: &mut [u8],
    options: ReadOptions,
    len: usize,
) -> Result<Option<usize>, FsError> {
    let count = read_limit(options, len).min(scratch.len());
    match file.read(&mut scratch[..count]) {
        Ok(n) => Ok(Some(n)),
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(err) => Err(map_io_error(err)),
    }
}

/// Strict UTF-8 decode over the cancellable bounded reader. Retains BOM.
pub fn read_text_file_cancellable(
    path: impl AsRef<Path>,
    options: ReadOptions,
    cancel: Option<&AtomicBool>,
) -> Result<String, FsError> {
    let bytes = read_file_cancellable(path, options, cancel)?;
    let text = String::from_utf8(bytes).map_err(|_| FsError::InvalidUtf8 {
        reason: "file contents are not UTF-8",
    })?;
    check_cancel(cancel)?;
    Ok(text)
}
/// Ordinary write; validates limits before creating/truncating.
pub fn write_file_with_options(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: WriteFileOptions,
) -> Result<(), FsError> {
    write_file_cancellable(path, bytes, options, None)
}
/// Cancellation does not roll back partial writes. Checks between 64 KiB slices.
pub fn write_file_cancellable(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: WriteFileOptions,
    cancel: Option<&AtomicBool>,
) -> Result<(), FsError> {
    let path = path.as_ref();
    let bytes = bytes.as_ref();
    validate_path(path)?;
    validate_mode(options.mode)?;
    if options.create_new && options.append {
        return Err(invalid("create_new conflicts with append"));
    }
    if options
        .max_bytes
        .is_some_and(|max| bytes.len() as u64 > max)
    {
        return Err(FsError::TooLarge {
            limit: options.max_bytes.unwrap(),
            actual: Some(bytes.len() as u64),
        });
    }
    check_cancel(cancel)?;
    let mut open = OpenOptions::new();
    // Never truncate until the opened fd is known to be a regular file.
    open.write(true)
        .create(options.create)
        .create_new(options.create_new)
        .append(options.append);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(options.mode.unwrap_or(0o666));
        open.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let mut file = ops::open_with_creation_gate(&open, path, options.create, options.create_new, 0)
        .map_err(|e| ops::map_open_file_error(path, e))?;
    ops::require_regular_then_prepare(&file, !options.append && !options.create_new)?;
    if let Some(mode) = options.mode {
        set_mode(&file, mode)?;
    }
    write_chunks(&mut file, bytes, cancel)?;
    check_cancel(cancel)
}
/// Checked-mode [`write_file_cancellable`]: same option semantics, but
/// the destination handle comes from a handle-relative no-follow open
/// (see [`super::checked::open_checked_nofollow`]). Truncation happens
/// only after the opened handle is proven a regular file; append and
/// exclusive-create semantics match the unchecked variant.
pub fn write_file_checked_nofollow_cancellable(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: WriteFileOptions,
    cancel: Option<&AtomicBool>,
) -> Result<(), FsError> {
    let path = path.as_ref();
    let bytes = bytes.as_ref();
    validate_path(path)?;
    validate_mode(options.mode)?;
    if options.create_new && options.append {
        return Err(invalid("create_new conflicts with append"));
    }
    if options
        .max_bytes
        .is_some_and(|max| bytes.len() as u64 > max)
    {
        return Err(FsError::TooLarge {
            limit: options.max_bytes.unwrap(),
            actual: Some(bytes.len() as u64),
        });
    }
    check_cancel(cancel)?;
    let mut file = super::checked::open_checked_nofollow(
        path,
        &super::checked::CheckedOpenOptions {
            write: true,
            create: options.create,
            create_new: options.create_new,
            append: options.append,
            nonblock: cfg!(unix),
            mode: options.mode.or(Some(0o666)),
            ..super::checked::CheckedOpenOptions::default()
        },
    )?;
    ops::require_regular_then_prepare(&file, !options.append && !options.create_new)?;
    if let Some(mode) = options.mode {
        set_mode(&file, mode)?;
    }
    write_chunks(&mut file, bytes, cancel)?;
    check_cancel(cancel)
}
fn write_chunks(
    file: &mut impl Write,
    bytes: &[u8],
    cancel: Option<&AtomicBool>,
) -> Result<(), FsError> {
    for chunk in bytes.chunks(65536) {
        let mut chunk = chunk;
        while !chunk.is_empty() {
            check_cancel(cancel)?;
            let n = file.write(chunk).map_err(map_io_error)?;
            if n == 0 {
                return Err(map_io_error(io::ErrorKind::WriteZero.into()));
            }
            chunk = &chunk[n..];
        }
    }
    Ok(())
}
/// Rust strings are already strict Unicode scalar UTF-8; BOM is retained.
pub fn write_text_file_with_options(
    path: impl AsRef<Path>,
    text: &str,
    options: WriteFileOptions,
) -> Result<(), FsError> {
    write_file_with_options(path, text.as_bytes(), options)
}
/// Strict scalar text write with cancellation; no duplicate encoded buffer.
pub fn write_text_file_cancellable(
    path: impl AsRef<Path>,
    text: &str,
    options: WriteFileOptions,
    cancel: Option<&AtomicBool>,
) -> Result<(), FsError> {
    write_file_cancellable(path, text.as_bytes(), options, cancel)
}
pub(crate) struct TempCleanup(pub PathBuf, bool);
impl Drop for TempCleanup {
    fn drop(&mut self) {
        if self.1 {
            let _ = fs::remove_file(&self.0);
        }
    }
}
/// Atomic exclusive native rename, never a check-then-replacing rename.
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(from.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let to = std::ffi::CString::new(to.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            from.as_c_str(),
            rustix::fs::CWD,
            to.as_c_str(),
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|e| io::Error::from_raw_os_error(e.raw_os_error()))
    }
    #[cfg(windows)]
    {
        ops::rename_noreplace_windows(from, to)
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )))]
    {
        let _ = (from, to);
        Err(io::ErrorKind::Unsupported.into())
    }
}
pub(crate) fn publish_exclusive(from: &Path, to: &Path) -> Result<(), FsError> {
    publish_with(from, to, rename_noreplace, |a, b| fs::hard_link(a, b))
}
fn publish_with(
    from: &Path,
    to: &Path,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
    hard_link: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<(), FsError> {
    match rename(from, to) {
        Ok(()) => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
            ) =>
        {
            {
                let _gate = creation_gate();
                hard_link(from, to).map_err(map_io_error)?;
            }
            // Cleanup is retried by the owning guard, and must not mask success.
            let _ = fs::remove_file(from);
            Ok(())
        }
        Err(e) => Err(map_io_error(e)),
    }
}
/// Atomic write with mode and cancellation. Cleanup never replaces first error.
pub fn write_file_atomic_with_options(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: AtomicFileOptions,
) -> Result<(), FsError> {
    write_file_atomic_cancellable(path, bytes, options, None)
}
/// Atomic cancellation checks before temp creation, between slices and before/
/// after commit. Abort after commit may accompany a committed destination.
pub fn write_file_atomic_cancellable(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: AtomicFileOptions,
    cancel: Option<&AtomicBool>,
) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    validate_mode(options.mode)?;
    let raw = path.as_os_str().as_encoded_bytes();
    if path.file_name().is_none()
        || raw == b"."
        || raw.ends_with(b"/.")
        || raw.ends_with(b"/")
        || (cfg!(windows) && (raw.ends_with(b"\\") || raw.ends_with(b"\\.")))
    {
        return Err(FsError::InvalidPath {
            reason: "atomic target must name a file",
            source: None,
        });
    }
    check_cancel(cancel)?;
    let parent = parent(path);
    let (cleanup, mut file) = temp_file(&MakeTempOptions {
        dir: Some(parent.into()),
        prefix: ".vael-".into(),
        suffix: String::new(),
    })?;
    if let Some(mode) = options.mode {
        set_mode(&file, mode)?;
    }
    write_chunks(&mut file, bytes.as_ref(), cancel)?;
    check_cancel(cancel)?;
    if options.sync {
        file.sync_all().map_err(map_io_error)?;
    }
    drop(file);
    check_cancel(cancel)?;
    if options.overwrite {
        fs::rename(&cleanup.0, path).map_err(map_io_error)?;
    } else {
        publish_exclusive(&cleanup.0, path)?;
    }
    // FS-10: with `sync: true` the parent-directory flush that makes the
    // rename durable is part of the contract; surface its error.
    #[cfg(unix)]
    if options.sync {
        let dir = File::open(parent).map_err(map_io_error)?;
        dir.sync_all().map_err(map_io_error)?;
    }
    check_cancel(cancel)
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
/// Follows a directory symlink, rechecks exclusive-creation races.
pub fn ensure_dir(path: impl AsRef<Path>) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(map_io_error(io::ErrorKind::NotADirectory.into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => match mkdir_with_mode(path, true, None) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == FsErrorCode::AlreadyExists => {
                if fs::metadata(path).map_err(map_io_error)?.is_dir() {
                    Ok(())
                } else {
                    Err(map_io_error(io::ErrorKind::NotADirectory.into()))
                }
            }
            Err(e) => Err(e),
        },
        Err(e) => Err(map_io_error(e)),
    }
}
fn require_regular(meta: &fs::Metadata) -> Result<(), FsError> {
    if meta.is_file() {
        Ok(())
    } else if meta.is_dir() {
        Err(map_io_error(io::ErrorKind::IsADirectory.into()))
    } else {
        Err(invalid("regular non-symlink file required"))
    }
}
/// Race-safe exclusive create; never truncates a concurrent creator's content.
pub fn ensure_file(path: impl AsRef<Path>) -> Result<(), FsError> {
    let normalized = ops::normalize_no_follow_path(path.as_ref())?;
    let path = normalized.as_ref();
    validate_path(path)?;
    match fs::symlink_metadata(path) {
        Ok(m) => require_regular(&m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            ensure_dir(parent(path))?;
            let opened = {
                let _gate = creation_gate();
                OpenOptions::new().write(true).create_new(true).open(path)
            };
            match opened {
                Ok(_) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    require_regular(&fs::symlink_metadata(path).map_err(map_io_error)?)
                }
                Err(e) => Err(map_io_error(e)),
            }
        }
        Err(e) => Err(map_io_error(e)),
    }
}
/// Exclusive hard link.
pub fn link(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> Result<(), FsError> {
    validate_path(source.as_ref())?;
    validate_path(destination.as_ref())?;
    let _gate = creation_gate();
    fs::hard_link(source, destination).map_err(map_io_error)
}
/// Idempotent only for the same non-symlink native inode.
pub fn ensure_link(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> Result<(), FsError> {
    let source_path = ops::normalize_no_follow_path(source.as_ref())?;
    let destination_path = ops::normalize_no_follow_path(destination.as_ref())?;
    let source = source_path.as_ref();
    let destination = destination_path.as_ref();
    validate_path(source)?;
    validate_path(destination)?;
    require_regular(&fs::symlink_metadata(source).map_err(map_io_error)?)?;
    ensure_dir(parent(destination))?;
    match link(source, destination) {
        Err(e) if e.code() == FsErrorCode::AlreadyExists => {
            let a = fs::symlink_metadata(source).map_err(map_io_error)?;
            let b = fs::symlink_metadata(destination).map_err(map_io_error)?;
            if a.is_file() && b.is_file() && ops::is_same_file(source, None, &a, destination)? {
                Ok(())
            } else {
                Err(e)
            }
        }
        result => result,
    }
}
/// Live target required; relative target is relative to the link's parent.
pub fn ensure_symlink(
    target: impl AsRef<Path>,
    destination: impl AsRef<Path>,
) -> Result<(), FsError> {
    let target = target.as_ref();
    let destination = destination.as_ref();
    validate_path(target)?;
    validate_path(destination)?;
    let absolute = lexical_absolute(&parent(destination).join(target))?;
    let meta = fs::metadata(&absolute).map_err(map_io_error)?;
    ensure_dir(parent(destination))?;
    let kind = if meta.is_dir() {
        SymlinkKind::Dir
    } else {
        SymlinkKind::File
    };
    match symlink(target, destination, kind) {
        Err(e) if e.code() == FsErrorCode::AlreadyExists => {
            if fs::symlink_metadata(destination)
                .map_err(map_io_error)?
                .file_type()
                .is_symlink()
            {
                let existing = fs::read_link(destination).map_err(map_io_error)?;
                if lexical_absolute(&parent(destination).join(existing))? == absolute {
                    return Ok(());
                }
            }
            Err(e)
        }
        result => result,
    }
}
/// Parity symlink policy, separate from legacy Node's mandatory kind hint.
/// Unix ignores validated hints. Windows rejects junctions; with no hint it
/// follows the target relative to the new link's parent to infer file/dir.
pub fn symlink_with_options(
    target: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    kind: Option<SymlinkKind>,
) -> Result<(), FsError> {
    let target = target.as_ref();
    let destination = destination.as_ref();
    validate_path(target)?;
    validate_path(destination)?;
    #[cfg(windows)]
    let kind = match kind {
        Some(SymlinkKind::Junction) => return Err(FsError::unsupported("directory junction")),
        Some(kind) => kind,
        None => {
            if fs::metadata(parent(destination).join(target))
                .map_err(map_io_error)?
                .is_dir()
            {
                SymlinkKind::Dir
            } else {
                SymlinkKind::File
            }
        }
    };
    #[cfg(not(windows))]
    let kind = kind.unwrap_or(SymlinkKind::File);
    symlink(target, destination, kind)
}
pub(crate) fn lexical_absolute(path: &Path) -> Result<PathBuf, FsError> {
    let absolute = std::path::absolute(path).map_err(map_io_error)?;
    let mut out = PathBuf::new();
    for part in absolute.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    Ok(out)
}
/// Root must be a real directory, not a symlink. Missing alone creates it.
pub fn empty_dir(path: impl AsRef<Path>) -> Result<(), FsError> {
    let normalized = ops::normalize_no_follow_path(path.as_ref())?;
    let path = normalized.as_ref();
    validate_path(path)?;
    #[cfg(unix)]
    {
        use ops::pinned;
        use rustix::{fd::AsFd, fs::CWD, io::Errno};

        let dir = match pinned::open_dir(CWD, path) {
            Ok(dir) => dir,
            Err(Errno::NOENT) => {
                ensure_dir(path)?;
                pinned::open_dir(CWD, path).map_err(pinned::fs_error)?
            }
            Err(Errno::LOOP) => return Err(map_io_error(io::ErrorKind::NotADirectory.into())),
            Err(err) => return Err(pinned::fs_error(err)),
        };
        for name in pinned::sorted_names(&dir, 65_536)? {
            pinned::remove(dir.as_fd(), Path::new(&name), 0)?;
        }
    }
    #[cfg(not(unix))]
    {
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() && !ops::is_symlink_or_reparse(&m) => {}
            Ok(_) => return Err(map_io_error(io::ErrorKind::NotADirectory.into())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => ensure_dir(path)?,
            Err(e) => return Err(map_io_error(e)),
        }
        #[cfg(windows)]
        let _directory = pin_real_windows_dir(path)?;
        for entry in readdir_sorted(path)? {
            let child = path.join(entry.name);
            let meta = fs::symlink_metadata(&child).map_err(map_io_error)?;
            reject_unknown_reparse(&meta)?;
            rm(child, RemoveOptions { recursive: true })?;
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn reject_unknown_reparse(meta: &fs::Metadata) -> Result<(), FsError> {
    if ops::is_symlink_or_reparse(meta) && !meta.file_type().is_symlink() {
        return Err(FsError::unsupported("filesystem reparse point"));
    }
    Ok(())
}

#[cfg(windows)]
fn pin_real_windows_dir(path: &Path) -> Result<File, FsError> {
    let dir = ops::pin_windows_entry(path).map_err(map_io_error)?;
    let meta = dir.metadata().map_err(map_io_error)?;
    if !meta.is_dir() || ops::is_symlink_or_reparse(&meta) {
        return Err(map_io_error(io::ErrorKind::NotADirectory.into()));
    }
    Ok(dir)
}
/// Ownership IDs are optional; neither is changed for None.
pub fn chown(path: impl AsRef<Path>, uid: Option<u32>, gid: Option<u32>) -> Result<(), FsError> {
    validate_path(path.as_ref())?;
    if uid == Some(u32::MAX) || gid == Some(u32::MAX) {
        return Err(invalid("ownership ID out of range"));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::chown(path, uid, gid).map_err(map_io_error)
    }
    #[cfg(not(unix))]
    {
        if uid.is_none() && gid.is_none() {
            Ok(())
        } else {
            Err(FsError::unsupported("ownership"))
        }
    }
}
/// Epoch seconds, finite and bounded to absolute 1e11 seconds.
pub fn utime(path: impl AsRef<Path>, atime_secs: f64, mtime_secs: f64) -> Result<(), FsError> {
    utimes(path, atime_secs, mtime_secs)
}
fn is_kind(path: &Path, directory: bool) -> Result<bool, FsError> {
    validate_path(path)?;
    match fs::metadata(path) {
        Ok(m) => Ok(if directory { m.is_dir() } else { m.is_file() }),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(map_io_error(e)),
    }
}
/// False only for missing/wrong-kind; other failures propagate.
pub fn isdir(path: impl AsRef<Path>) -> Result<bool, FsError> {
    is_kind(path.as_ref(), true)
}
/// Follows symlinks; false only for missing/wrong-kind.
pub fn isfile(path: impl AsRef<Path>) -> Result<bool, FsError> {
    is_kind(path.as_ref(), false)
}

fn temp_path(options: &MakeTempOptions) -> Result<PathBuf, FsError> {
    for part in [&options.prefix, &options.suffix] {
        if part.contains(['/', '\\', '\0']) {
            return Err(invalid("temporary name contains separator or NUL"));
        }
    }
    let dir = options.dir.clone().unwrap_or_else(std::env::temp_dir);
    validate_path(&dir)?;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(map_getrandom_error)?;
    let mut name = options.prefix.clone();
    use std::fmt::Write;
    for byte in bytes {
        let _ = write!(name, "{byte:02x}");
    }
    name.push_str(&options.suffix);
    let mut components = Path::new(&name).components();
    if (cfg!(windows) && name.contains(':'))
        || !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(invalid("temporary name must be one normal component"));
    }
    let path = dir.join(name);
    path_string(&path)?;
    Ok(path)
}
fn temp_file(options: &MakeTempOptions) -> Result<(TempCleanup, File), FsError> {
    temp_file_with(options, temp_path)
}
fn temp_file_with(
    options: &MakeTempOptions,
    mut candidate: impl FnMut(&MakeTempOptions) -> Result<PathBuf, FsError>,
) -> Result<(TempCleanup, File), FsError> {
    for _ in 0..16 {
        let path = candidate(options)?;
        let mut open = OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        let opened = {
            let _gate = creation_gate();
            open.open(&path)
        };
        match opened {
            Ok(file) => return Ok((TempCleanup(path, true), file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(map_io_error(e)),
        }
    }
    Err(map_io_error(io::ErrorKind::Other.into()))
}
/// Creates and closes a persistent exclusive private file; caller removes it.
pub fn mktemp(options: MakeTempOptions) -> Result<PathBuf, FsError> {
    let (mut cleanup, file) = temp_file(&options)?;
    drop(file);
    let path = cleanup.0.clone();
    cleanup.1 = false;
    Ok(path)
}
/// Creates persistent private directory; caller removes it.
pub fn mkdtemp(options: MakeTempOptions) -> Result<PathBuf, FsError> {
    for _ in 0..16 {
        let path = temp_path(&options)?;
        match mkdir_with_mode(&path, false, Some(0o700)) {
            Ok(()) => return Ok(path),
            Err(e) if e.code() == FsErrorCode::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(map_io_error(io::ErrorKind::Other.into()))
}
/// Sorted UTF-8 snapshot, at most 65,536 entries.
pub fn readdir_sorted(path: impl AsRef<Path>) -> Result<Vec<DirEntry>, FsError> {
    readdir_bounded(path.as_ref(), 65536)
}
pub(crate) fn readdir_bounded(path: &Path, cap: usize) -> Result<Vec<DirEntry>, FsError> {
    readdir_bounded_budget(path, cap, None)
}

pub(crate) fn readdir_bounded_budget(
    path: &Path,
    cap: usize,
    max_bytes: Option<usize>,
) -> Result<Vec<DirEntry>, FsError> {
    validate_path(path)?;
    let mut result = Vec::new();
    let mut used = 0usize;
    for item in fs::read_dir(path).map_err(map_io_error)? {
        if result.len() >= cap {
            return Err(limit(cap));
        }
        let item = item.map_err(map_io_error)?;
        let ft = item.file_type().map_err(map_io_error)?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| FsError::InvalidUtf8 {
                reason: "entry name is not UTF-8",
            })?;
        if let Some(limit_bytes) = max_bytes {
            let next = used.saturating_add(name.len());
            if next > limit_bytes {
                return Err(limit(limit_bytes));
            }
            used = next;
        }
        result.try_reserve(1).map_err(|_| limit(cap))?;
        result.push(DirEntry {
            name,
            is_file: ft.is_file(),
            is_directory: ft.is_dir(),
            is_symlink: ft.is_symlink(),
        });
    }
    result.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(result)
}

fn validate_copy(source: &Path, destination: &Path, moving: bool) -> Result<fs::Metadata, FsError> {
    validate_path(source)?;
    validate_path(destination)?;
    let meta = fs::symlink_metadata(source).map_err(map_io_error)?;
    let source_dir = meta.is_dir() && !ops::is_symlink_or_reparse(&meta);
    let src = if source_dir {
        ops::resolve_path_for_descendant_check(source)?
    } else {
        entry_location(source)?
    };
    let dst = if source_dir {
        ops::resolve_path_for_descendant_check(destination)?
    } else {
        entry_location(destination)?
    };
    if source_dir && dst.starts_with(&src) {
        return Err(if moving {
            FsError::SubdirectoryMove
        } else {
            invalid("directory copy into itself or descendant")
        });
    }
    if !moving
        && (src == dst
            || (fs::symlink_metadata(destination).is_ok_and(|m| !ops::is_symlink_or_reparse(&m))
                && ops::is_same_file(source, None, &meta, destination)?))
    {
        return Err(invalid("copy onto same file"));
    }
    Ok(meta)
}
fn entry_location(path: &Path) -> Result<PathBuf, FsError> {
    match path.file_name() {
        Some(name) => Ok(ops::resolve_path_for_descendant_check(parent(path))?.join(name)),
        None => ops::resolve_path_for_descendant_check(path),
    }
}
/// Copy no-follow tree, depth <=64, inspected entries <=100,000.
pub fn copy_entry(
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    options: CopyTreeOptions,
) -> Result<(), FsError> {
    let source_path = ops::normalize_no_follow_path(source.as_ref())?;
    let destination_path = ops::normalize_no_follow_path(destination.as_ref())?;
    let source = source_path.as_ref();
    let destination = destination_path.as_ref();
    validate_copy(source, destination, false)?;
    copy_tree(source, destination, options, 0, &mut 100_000, false)
}
/// Strict parity copyFile: same-object copies are INVALID_ARGUMENT. The legacy
/// copy_file retains its established safe no-op for Node compatibility.
pub fn copy_file_with_options(
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    options: CopyOptions,
) -> Result<(), FsError> {
    let source = source.as_ref();
    let destination = destination.as_ref();
    validate_path(source)?;
    validate_path(destination)?;
    let meta = fs::metadata(source).map_err(map_io_error)?;
    if ops::is_same_file(source, None, &meta, destination)? {
        return Err(invalid("copy onto same file"));
    }
    copy_file(source, destination, options)
}

fn copy_tree(
    source: &Path,
    destination: &Path,
    options: CopyTreeOptions,
    depth: usize,
    remaining: &mut usize,
    moving: bool,
) -> Result<(), FsError> {
    #[cfg(unix)]
    {
        use rustix::fs::CWD;
        copy_tree_at(
            (CWD, source),
            (CWD, destination),
            options,
            depth,
            remaining,
            moving,
        )
    }
    #[cfg(not(unix))]
    {
        copy_tree_by_path(source, destination, options, depth, remaining, moving)
    }
}

fn count_copy_entry(depth: usize, remaining: &mut usize) -> Result<(), FsError> {
    if depth > 64 || *remaining == 0 {
        return Err(limit(100_000));
    }
    *remaining -= 1;
    Ok(())
}

fn copy_times(meta: &fs::Metadata, preserve: bool) -> Result<Option<fs::FileTimes>, FsError> {
    if !preserve {
        return Ok(None);
    }
    Ok(Some(
        fs::FileTimes::new()
            .set_accessed(
                meta.accessed()
                    .map_err(|_| FsError::unsupported("access time"))?,
            )
            .set_modified(
                meta.modified()
                    .map_err(|_| FsError::unsupported("modification time"))?,
            ),
    ))
}

/// Copy-destination permissions with setuid/setgid/sticky stripped (FS-01).
#[cfg(unix)]
fn stripped_copy_permissions(permissions: &fs::Permissions) -> fs::Permissions {
    use std::os::unix::fs::PermissionsExt as _;
    fs::Permissions::from_mode(permissions.mode() & 0o777)
}

/// Non-Unix copy permissions (no special bits in `Permissions` there).
#[cfg(not(unix))]
fn stripped_copy_permissions(permissions: &fs::Permissions) -> fs::Permissions {
    permissions.clone()
}

#[cfg(unix)]
fn copy_tree_at(
    (src_parent, source): (rustix::fd::BorrowedFd<'_>, &Path),
    (dst_parent, destination): (rustix::fd::BorrowedFd<'_>, &Path),
    options: CopyTreeOptions,
    depth: usize,
    remaining: &mut usize,
    moving: bool,
) -> Result<(), FsError> {
    use ops::pinned::{self, fs_error};
    use rustix::{
        fd::AsFd,
        fs::{FileType, Mode, OFlags, fstat, mkdirat, openat, readlinkat, symlinkat},
        io::Errno,
    };
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};

    count_copy_entry(depth, remaining)?;
    let expected = pinned::lstat(src_parent, source).map_err(fs_error)?;
    let kind = FileType::from_raw_mode(expected.st_mode);
    let src = match kind {
        FileType::Directory => Some(pinned::open_dir(src_parent, source).map_err(fs_error)?),
        FileType::RegularFile => Some(File::from(
            openat(
                src_parent,
                source,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(fs_error)?,
        )),
        FileType::Symlink => None,
        _ => return Err(FsError::unsupported("special file copy")),
    };
    let metadata = src
        .as_ref()
        .map(|file| {
            pinned::verify(&fstat(file).map_err(fs_error)?, &expected)?;
            file.metadata().map_err(map_io_error)
        })
        .transpose()?;
    let target = if kind == FileType::Symlink {
        if options.preserve_timestamps && !moving {
            return Err(FsError::unsupported("symlink timestamps"));
        }
        let target = readlinkat(src_parent, source, Vec::new()).map_err(fs_error)?;
        pinned::verify(
            &pinned::lstat(src_parent, source).map_err(fs_error)?,
            &expected,
        )?;
        validate_path(Path::new(std::ffi::OsStr::from_bytes(target.to_bytes())))?;
        Some(target)
    } else {
        None
    };
    let times = metadata
        .as_ref()
        .map(|meta| copy_times(meta, options.preserve_timestamps))
        .transpose()?
        .flatten();

    let merge_dir = match pinned::lstat(dst_parent, destination) {
        Ok(existing) => {
            if !options.overwrite {
                return Err(map_io_error(io::ErrorKind::AlreadyExists.into()));
            }
            if pinned::same_entry(&expected, &existing) {
                return Err(invalid("copy onto same file"));
            }
            // FS-08: `overwrite` merges same-kind entries; it must never
            // recursively delete a directory to place a file (or vice versa).
            // A symlink is replaced, not followed, even when it points at a directory.
            let existing_kind = FileType::from_raw_mode(existing.st_mode);
            let existing_is_link = existing_kind == FileType::Symlink;
            let existing_is_dir = existing_kind == FileType::Directory;
            if !existing_is_link {
                if kind == FileType::Directory && !existing_is_dir {
                    return Err(map_io_error(io::ErrorKind::NotADirectory.into()));
                }
                if kind != FileType::Directory && existing_is_dir {
                    return Err(map_io_error(io::ErrorKind::IsADirectory.into()));
                }
            }
            if kind == FileType::Directory && existing_is_dir {
                Some(existing)
            } else {
                pinned::remove(dst_parent, destination, 0)?;
                None
            }
        }
        Err(Errno::NOENT) => None,
        Err(err) => return Err(fs_error(err)),
    };

    if let Some(target) = target {
        let _gate = creation_gate();
        return symlinkat(target.as_c_str(), dst_parent, destination).map_err(fs_error);
    }
    let mut src = src.expect("regular file or directory");
    let permissions = metadata.expect("metadata from open file").permissions();
    let dst = if kind == FileType::Directory {
        if merge_dir.is_none() {
            let mkdir = || {
                let _gate = creation_gate();
                mkdirat(dst_parent, destination, Mode::from_raw_mode(0o777))
            };
            match mkdir() {
                Err(Errno::NOENT) if depth == 0 => {
                    mkdir_with_mode(parent(destination), true, None)?;
                    mkdir().map_err(fs_error)?;
                }
                result => result.map_err(fs_error)?,
            }
        }
        let dst = pinned::open_dir(dst_parent, destination).map_err(fs_error)?;
        if let Some(expected) = merge_dir {
            pinned::verify(&fstat(&dst).map_err(fs_error)?, &expected)?;
        }
        for name in pinned::sorted_names(&src, if depth >= 64 { 0 } else { *remaining })? {
            let name = Path::new(&name);
            copy_tree_at(
                (src.as_fd(), name),
                (dst.as_fd(), name),
                options,
                depth + 1,
                remaining,
                moving,
            )?;
        }
        dst
    } else {
        let mut dst = {
            let _gate = creation_gate();
            File::from(
                openat(
                    dst_parent,
                    destination,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    // RawMode is u16 on macOS and u32 on Linux; the mask fits both.
                    #[allow(clippy::unnecessary_cast)]
                    Mode::from_raw_mode(
                        ((permissions.mode() & 0o777) | 0o200) as rustix::fs::RawMode,
                    ),
                )
                .map_err(fs_error)?,
            )
        };
        io::copy(&mut src, &mut dst).map_err(map_io_error)?;
        dst
    };
    if let Some(times) = times {
        dst.set_times(times).map_err(map_io_error)?;
    }
    dst.set_permissions(stripped_copy_permissions(&permissions))
        .map_err(map_io_error)
}

#[cfg(not(unix))]
fn copy_tree_by_path(
    source: &Path,
    destination: &Path,
    options: CopyTreeOptions,
    depth: usize,
    remaining: &mut usize,
    moving: bool,
) -> Result<(), FsError> {
    count_copy_entry(depth, remaining)?;
    #[cfg(windows)]
    let pinned_source = ops::pin_windows_entry(source).map_err(map_io_error)?;
    #[cfg(windows)]
    let meta = pinned_source.metadata().map_err(map_io_error)?;
    #[cfg(not(windows))]
    let meta = fs::symlink_metadata(source).map_err(map_io_error)?;
    reject_unknown_reparse(&meta)?;
    let is_link = meta.file_type().is_symlink();
    if !meta.is_file() && !meta.is_dir() && !is_link {
        return Err(FsError::unsupported("special file copy"));
    }
    if options.preserve_timestamps && is_link && !moving {
        return Err(FsError::unsupported("symlink timestamps"));
    }
    let times = copy_times(&meta, options.preserve_timestamps && !is_link)?;
    match fs::symlink_metadata(destination) {
        Ok(m) => {
            if !options.overwrite {
                return Err(map_io_error(io::ErrorKind::AlreadyExists.into()));
            }
            reject_unknown_reparse(&m)?;
            // FS-08: refuse file<->directory kind replacement on overwrite.
            if meta.is_dir() && !m.is_dir() {
                return Err(map_io_error(io::ErrorKind::NotADirectory.into()));
            }
            if !meta.is_dir() && m.is_dir() && !ops::is_symlink_or_reparse(&m) {
                return Err(map_io_error(io::ErrorKind::IsADirectory.into()));
            }
            if !(meta.is_dir() && m.is_dir() && !ops::is_symlink_or_reparse(&m)) {
                rm(destination, RemoveOptions { recursive: true })?;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(map_io_error(e)),
    }
    if is_link {
        let target = fs::read_link(source).map_err(map_io_error)?;
        #[cfg(windows)]
        use std::os::windows::fs::FileTypeExt;
        #[cfg(windows)]
        let kind = if meta.file_type().is_symlink_dir() {
            SymlinkKind::Dir
        } else {
            SymlinkKind::File
        };
        #[cfg(not(windows))]
        let kind = SymlinkKind::File;
        symlink(target, destination, kind)?;
    } else if meta.is_dir() {
        mkdir_with_mode(destination, true, None)?;
        #[cfg(windows)]
        let _directory = pin_real_windows_dir(destination)?;
        for entry in readdir_bounded(source, if depth >= 64 { 0 } else { *remaining })? {
            copy_tree_by_path(
                &source.join(&entry.name),
                &destination.join(&entry.name),
                options,
                depth + 1,
                remaining,
                moving,
            )?;
        }
        if let Some(times) = times {
            ops::open_for_utimes(destination)?
                .set_times(times)
                .map_err(map_io_error)?;
        }
        fs::set_permissions(destination, stripped_copy_permissions(&meta.permissions()))
            .map_err(map_io_error)?;
    } else if meta.is_file() {
        copy_file(
            source,
            destination,
            CopyOptions {
                overwrite: options.overwrite,
            },
        )?;
        if let Some(times) = times {
            #[cfg(windows)]
            let _destination = {
                let file = ops::pin_windows_entry(destination).map_err(map_io_error)?;
                let meta = file.metadata().map_err(map_io_error)?;
                if !meta.is_file() || ops::is_symlink_or_reparse(&meta) {
                    return Err(invalid("copy destination is not a regular file"));
                }
                file
            };
            ops::open_for_utimes(destination)?
                .set_times(times)
                .map_err(map_io_error)?;
        }
    } else {
        return Err(FsError::unsupported("special file copy"));
    }
    Ok(())
}
/// Move atomically no-clobber, falling back on EXDEV only. Failed copy retains
/// source; removal failure can leave both names. Not a tree transaction.
pub fn move_entry(
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    options: MoveOptions,
) -> Result<(), FsError> {
    move_with(source.as_ref(), destination.as_ref(), options, |a, b| {
        if options.overwrite {
            fs::rename(a, b)
        } else {
            rename_noreplace(a, b)
        }
    })
}
fn move_with(
    source: &Path,
    destination: &Path,
    options: MoveOptions,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<(), FsError> {
    let source_path = ops::normalize_no_follow_path(source)?;
    let destination_path = ops::normalize_no_follow_path(destination)?;
    let source = source_path.as_ref();
    let destination = destination_path.as_ref();
    let meta = validate_copy(source, destination, true)?;
    if !meta.is_dir()
        && (entry_location(source)? == entry_location(destination)?
            || (!ops::is_symlink_or_reparse(&meta)
                && fs::symlink_metadata(destination)
                    .is_ok_and(|m| !ops::is_symlink_or_reparse(&m))
                && ops::is_same_file(source, None, &meta, destination)?))
    {
        return Ok(());
    }
    if options.overwrite {
        match fs::symlink_metadata(destination) {
            Ok(dest_meta) => {
                if dest_meta.is_dir()
                    && !ops::is_symlink_or_reparse(&dest_meta)
                    && entry_location(source)?
                        .starts_with(ops::resolve_path_for_descendant_check(destination)?)
                {
                    return Err(FsError::SubdirectoryMove);
                }
                rm(destination, RemoveOptions { recursive: true })?;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(map_io_error(err)),
        }
    }
    match rename(source, destination) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_tree(
                source,
                destination,
                CopyTreeOptions {
                    overwrite: options.overwrite,
                    preserve_timestamps: true,
                },
                0,
                &mut 100_000,
                true,
            )?;
            rm(source, RemoveOptions { recursive: true })
        }
        Err(e) => Err(map_io_error(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn directory_operations_use_the_open_handle_after_rename() {
        use ops::pinned;
        use rustix::{fd::AsFd, fs::CWD};

        let d = tempfile::tempdir().unwrap();
        let input = d.path().join("input");
        mkdir_with_mode(&input, false, None).unwrap();
        fs::write(input.join("file"), b"content").unwrap();
        let handle = pinned::open_dir(CWD, &input).unwrap();
        let renamed = d.path().join("renamed");
        fs::rename(&input, &renamed).unwrap();

        assert_eq!(pinned::sorted_names(&handle, 1).unwrap(), ["file"]);
        let output = d.path().join("output");
        copy_tree_at(
            (handle.as_fd(), Path::new("file")),
            (CWD, &output),
            CopyTreeOptions::default(),
            0,
            &mut 1,
            false,
        )
        .unwrap();
        assert_eq!(fs::read(output).unwrap(), b"content");
        pinned::remove(handle.as_fd(), Path::new("file"), 0).unwrap();
        assert!(fs::read_dir(renamed).unwrap().next().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn exdev_tree_preserves_links_and_special_file_failure_keeps_source() {
        let d = tempfile::tempdir().unwrap();
        let source = d.path().join("source");
        let dest = d.path().join("dest");
        ensure_file(source.join("file")).unwrap();
        fs::write(source.join("file"), b"content").unwrap();
        symlink_with_options("file", source.join("link"), None).unwrap();
        move_with(&source, &dest, MoveOptions::default(), |_, _| {
            Err(io::ErrorKind::CrossesDevices.into())
        })
        .unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(dest.join("link")).unwrap(), b"content");
        assert_eq!(fs::read_link(dest.join("link")).unwrap(), Path::new("file"));
        ensure_dir(&source).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(source.join("socket")).unwrap();
        let failed = d.path().join("failed");
        let result = move_with(&source, &failed, MoveOptions::default(), |_, _| {
            Err(io::ErrorKind::CrossesDevices.into())
        });
        assert_eq!(result.unwrap_err().code(), FsErrorCode::Unsupported);
        assert!(source.join("socket").exists());
        assert_eq!(
            lstat_rich(source.join("socket")).unwrap().is_socket,
            Some(true)
        );
    }
    #[test]
    fn exclusive_publication_never_replaces_when_capabilities_fail() {
        let d = tempfile::tempdir().unwrap();
        let source = d.path().join("temp");
        let dest = d.path().join("dest");
        fs::write(&source, b"new").unwrap();
        fs::write(&dest, b"original").unwrap();
        let unsupported = |_: &Path, _: &Path| Err(io::ErrorKind::Unsupported.into());
        assert_eq!(
            publish_with(&source, &dest, unsupported, unsupported)
                .unwrap_err()
                .code(),
            FsErrorCode::Unsupported
        );
        assert_eq!(fs::read(&source).unwrap(), b"new");
        assert_eq!(fs::read(&dest).unwrap(), b"original");
        assert_eq!(
            publish_with(&source, &dest, unsupported, |a, b| fs::hard_link(a, b))
                .unwrap_err()
                .code(),
            FsErrorCode::AlreadyExists
        );
        fs::remove_file(&dest).unwrap();
        publish_with(&source, &dest, unsupported, |a, b| fs::hard_link(a, b)).unwrap();
        assert_eq!(fs::read(dest).unwrap(), b"new");
        assert!(!source.exists());
    }
    #[test]
    fn temp_collision_budget_and_entropy_failure_are_nondestructive() {
        let d = tempfile::tempdir().unwrap();
        let occupied = d.path().join("occupied");
        fs::write(&occupied, b"original").unwrap();
        let options = MakeTempOptions::default();
        let mut attempts = 0;
        let result = temp_file_with(&options, |_| {
            attempts += 1;
            Ok(occupied.clone())
        });
        assert!(matches!(result, Err(FsError::Io { .. })));
        assert_eq!(attempts, 16);
        assert_eq!(fs::read(&occupied).unwrap(), b"original");
        let result = temp_file_with(&options, |_| {
            Err(map_getrandom_error(getrandom::Error::UNEXPECTED))
        });
        assert!(matches!(result, Err(FsError::Io { .. })));
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
    #[test]
    fn writes_check_cancellation_between_slices_and_refuse_zero_progress() {
        struct Writer<'a> {
            count: usize,
            cancel: &'a AtomicBool,
            zero: bool,
        }
        impl Write for Writer<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.zero {
                    return Ok(0);
                }
                assert!(bytes.len() <= 65536);
                self.count += bytes.len();
                self.cancel.store(true, Ordering::Release);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let cancel = AtomicBool::new(false);
        let mut writer = Writer {
            count: 0,
            cancel: &cancel,
            zero: false,
        };
        assert_eq!(
            write_chunks(&mut writer, &vec![0; 131072], Some(&cancel))
                .unwrap_err()
                .code(),
            FsErrorCode::Aborted
        );
        assert_eq!(writer.count, 65536);
        writer.zero = true;
        assert_eq!(
            write_chunks(&mut writer, b"nonempty", None)
                .unwrap_err()
                .code(),
            FsErrorCode::Io
        );
    }
    #[test]
    fn bounded_copy_and_readdir_stop_before_materialization() {
        let d = tempfile::tempdir().unwrap();
        ensure_file(d.path().join("a/f")).unwrap();
        let dest = tempfile::tempdir().unwrap();
        assert_eq!(
            copy_tree(
                &d.path().join("a"),
                &dest.path().join("copy"),
                CopyTreeOptions::default(),
                0,
                &mut 1,
                false
            )
            .unwrap_err()
            .code(),
            FsErrorCode::TooLarge
        );
        assert_eq!(
            copy_tree(
                d.path(),
                &dest.path().join("too-deep"),
                CopyTreeOptions::default(),
                65,
                &mut 10,
                false
            )
            .unwrap_err()
            .code(),
            FsErrorCode::TooLarge
        );
        assert!(!dest.path().join("too-deep").exists());
        assert_eq!(
            readdir_bounded(d.path(), 0).unwrap_err().code(),
            FsErrorCode::TooLarge
        );
    }
    #[cfg(unix)]
    #[test]
    fn failed_source_removal_after_exdev_leaves_both_copies() {
        use std::os::unix::fs::PermissionsExt;
        // This fixture deliberately tests permission behavior, not root bypass.
        if uid() == Some(0) {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let parent = d.path().join("source-dir");
        ensure_file(parent.join("source")).unwrap();
        fs::write(parent.join("source"), b"keep").unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
        let dest = d.path().join("dest");
        let result = move_with(
            &parent.join("source"),
            &dest,
            MoveOptions::default(),
            |_, _| Err(io::ErrorKind::CrossesDevices.into()),
        );
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap_err().code(), FsErrorCode::PermissionDenied);
        assert_eq!(fs::read(parent.join("source")).unwrap(), b"keep");
        assert_eq!(fs::read(dest).unwrap(), b"keep");
    }
    #[test]
    fn exdev_success_and_failed_copy_retain_source() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let dest = dir.path().join("dest");
        fs::write(&source, b"content").unwrap();
        fs::write(&dest, b"occupied").unwrap();
        let exdev = |_: &Path, _: &Path| Err(io::ErrorKind::CrossesDevices.into());
        assert_eq!(
            move_with(&source, &dest, MoveOptions::default(), exdev)
                .unwrap_err()
                .code(),
            FsErrorCode::AlreadyExists
        );
        assert_eq!(fs::read(&source).unwrap(), b"content");
        fs::remove_file(&dest).unwrap();
        move_with(&source, &dest, MoveOptions::default(), exdev).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(dest).unwrap(), b"content");
    }
}
