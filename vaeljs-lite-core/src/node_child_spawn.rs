//! Streaming `node:child_process.spawn` table for the QuickJS runtime.
//!
//! Backed by [`std::process::Command`] plus reader and waiter threads. Those
//! threads complete pending reads and waits directly: the host registers a
//! poster, and the poster enqueues a [`crate::reactor::CompletionQueue`] event.
//! [`crate::reactor::HostReactor`] worker-pool threads are never parked for the
//! lifetime of a pipe read or `wait`. Each runtime holds at most
//! [`MAX_STREAMING_CHILDREN`] children. `Drop` sends SIGKILL (`Child::kill`)
//! to ref'd children, reaps leftovers without holding the child mutex across
//! `wait`, and joins their reader/waiter threads; `unref()`ed children are
//! detached (SEC-H1) — explicit `kill()`/`timeout`/`AbortSignal`/`maxBuffer`
//! overflow still kills them via `kill_and_reap`.

use std::collections::{HashMap, VecDeque};
#[cfg(not(windows))]
use std::io::Write;
use std::io::{self, ErrorKind, Read};
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
#[cfg(not(any(unix, windows)))]
use std::process::ChildStdin;
#[cfg(any(unix, windows))]
use std::process::Stdio;
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use vaeljs_node_core::NodeCoreError;
use vaeljs_node_core::child_process::{
    ChildBufferReservation, MAX_STREAMING_CHILDREN, SpawnOptions, StdioMode, extract_signal,
    resolve_program_for_spawn, validate_spawn_inputs,
};

const READ_CHUNK: usize = 16 * 1024;

/// R8: bound how long one chunk may sit backpressured in [`PipeEnd::push`]
/// with NO consumption progress (no `arm` pop shrinking `buf.total`). An
/// actively consuming stream resets this deadline on every pop, so slow
/// consumers never hit spurious overflow; a pipe JS never reads overflows
/// deterministically within this window instead of parking its reader
/// thread (and its `Arc<LiveChild>`/`Arc<PipeEnd>` / shared-budget charge)
/// forever — which also deadlocked `LiteChildTable::drop`'s thread join.
/// Kill/timeout/release/detach paths wake the push in 0 ms via
/// `LiveChild::close_pipes`, well before this deadline.
const MAX_BACKPRESSURE_STALL: Duration = Duration::from_secs(2);

/// Successful streaming spawn handle.
pub(crate) struct SpawnStart {
    pub id: u32,
    pub pid: u32,
}

/// Why a streaming spawn did not start.
pub(crate) enum SpawnStartError {
    /// Argument validation failed. The host should throw synchronously.
    Validation(NodeCoreError),
    /// The operating system refused the spawn. Emit `'error'` asynchronously.
    Failed { code: &'static str, message: String },
}

/// One pulled stdout or stderr chunk.
///
/// R3-H2: `reservation` charges the chunk's bytes against the shared
/// 64 MiB budget and must stay alive until the host has converted the
/// bytes for JS (`TypedArray`/`Buffer` construction); dropping it
/// releases the charge.
pub(crate) struct ReadChunk {
    pub bytes: Option<Vec<u8>>,
    pub overflow: bool,
    pub reservation: ChildBufferReservation,
}

/// Exit observation for a streaming child.
#[derive(Clone)]
pub(crate) struct WaitResult {
    pub status: Option<i32>,
    pub signal: Option<String>,
    pub error_code: Option<&'static str>,
    pub error_message: Option<String>,
}

/// Invoked on the reader thread when a chunk, EOF, or overflow is ready.
pub(crate) type ReadPoster = Box<dyn FnOnce(ReadChunk) + Send>;

/// Invoked on the waiter thread when the child has been reaped.
pub(crate) type WaitPoster = Box<dyn FnOnce(WaitResult) + Send>;

/// Result of arming a stdout or stderr pull.
pub(crate) enum ArmRead {
    /// A chunk, EOF, or overflow is already available. The poster was not stored.
    Ready(ReadChunk),
    /// The poster will run when the reader thread produces a result.
    Armed,
}

struct PipeBuf {
    /// Queued chunks with the [`ChildBufferReservation`] charging their
    /// bytes against the shared budget until JS conversion (R3-H2).
    chunks: VecDeque<(Vec<u8>, ChildBufferReservation)>,
    total: usize,
    eof: bool,
    overflow: bool,
    /// Set by `mark_eof`/`mark_overflow`: a reader blocked on backpressure
    /// wakes and aborts instead of queueing (kill/drop/shutdown paths).
    closed: bool,
    waiters: VecDeque<ReadPoster>,
}

/// Outcome of [`PipeEnd::push`] for the reader thread.
enum PushOutcome {
    /// Chunk handed off or queued.
    Delivered,
    /// Per-pipe `maxBuffer` (single chunk larger than the cap) or the
    /// shared budget tripped: kill the child and surface overflow.
    Overflow,
    /// Pipe closed (kill/drop/EOF) while the reader was backpressured:
    /// stop quietly without flagging overflow.
    Aborted,
}

struct PipeEnd {
    buf: Mutex<PipeBuf>,
    /// Signalled when popping a chunk frees queue space (`arm`).
    space: std::sync::Condvar,
    /// Isolate-wide buffered-byte counter (NCP-10 budget).
    shared_total: Arc<AtomicUsize>,
    /// R9 test sync: true while a push is in its backpressure wait.
    #[cfg(test)]
    waiting_for_space: AtomicBool,
    /// R9 test sync: number of times a push entered that wait.
    #[cfg(test)]
    blocked_entries: AtomicUsize,
}

impl PipeEnd {
    fn new(shared_total: Arc<AtomicUsize>) -> Self {
        Self {
            buf: Mutex::new(PipeBuf {
                chunks: VecDeque::new(),
                total: 0,
                eof: false,
                overflow: false,
                closed: false,
                waiters: VecDeque::new(),
            }),
            space: std::sync::Condvar::new(),
            shared_total,
            #[cfg(test)]
            waiting_for_space: AtomicBool::new(false),
            #[cfg(test)]
            blocked_entries: AtomicUsize::new(0),
        }
    }

    /// R9 test sync: whether a push has entered its backpressure wait.
    #[cfg(test)]
    fn is_waiting_for_space(&self) -> bool {
        self.waiting_for_space.load(Ordering::Acquire)
    }

    /// R9 test sync: how many times a push entered the backpressure wait.
    #[cfg(test)]
    fn blocked_count(&self) -> usize {
        self.blocked_entries.load(Ordering::Acquire)
    }

    /// Push with the production [`MAX_BACKPRESSURE_STALL`] deadline.
    fn push(&self, bytes: &[u8], max_buffer: usize) -> PushOutcome {
        self.push_with_stall_limit(bytes, max_buffer, MAX_BACKPRESSURE_STALL)
    }

    /// Push with an explicit stall limit (test seam for R9: unit tests
    /// pass a fast limit so a real blocked push can be observed).
    fn push_with_stall_limit(
        &self,
        bytes: &[u8],
        max_buffer: usize,
        stall_limit: Duration,
    ) -> PushOutcome {
        enum Action {
            Overflow(VecDeque<ReadPoster>),
            Handoff(ReadPoster, ChildBufferReservation),
            Queued,
            Aborted,
        }
        // R8 bounded non-consumption stall: armed when this chunk first
        // blocks, reset whenever an `arm` pop shrinks `buf.total` (active
        // consumption), expired into `Overflow` when JS never consumes.
        let mut stall_deadline: Option<Instant> = None;
        let mut last_blocked_total: Option<usize> = None;
        let action = {
            let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
            loop {
                if buf.closed {
                    break Action::Aborted;
                }
                if buf.overflow {
                    break Action::Overflow(std::mem::take(&mut buf.waiters));
                }
                let next = buf.total.saturating_add(bytes.len());
                if next > max_buffer {
                    if bytes.len() > max_buffer {
                        // A single chunk larger than the cap can never be
                        // buffered-in-transit (NCP-17): overflow now.
                        buf.overflow = true;
                        break Action::Overflow(std::mem::take(&mut buf.waiters));
                    }
                    // Backpressure (NCP-17): the JS consumer is flowing
                    // but momentarily behind this reader thread. Block
                    // (holding only this one chunk) until `arm` pops a
                    // queued chunk and frees space, instead of killing a
                    // child whose output is being consumed. `maxBuffer`
                    // bounds JS-heap buffered bytes; OS-pipe backpressure
                    // alone would pace the child, but this thread drains
                    // the OS pipe into the heap queue ahead of the JS hop.
                    //
                    // R8 bounded stall: reset the deadline whenever a
                    // pop shrank `buf.total` since we last blocked
                    // (active consumption makes progress in ms); expire
                    // into Overflow when the queue stays over
                    // `maxBuffer` with no consumption for the whole
                    // window (abandoned/unread pipe). A single chunk
                    // larger than `maxBuffer` (incl. `maxBuffer == 0`)
                    // already overflowed immediately above.
                    let now = Instant::now();
                    if last_blocked_total.is_some_and(|prev| buf.total < prev) {
                        stall_deadline = Some(now + stall_limit);
                    }
                    last_blocked_total = Some(buf.total);
                    let deadline = *stall_deadline.get_or_insert_with(|| now + stall_limit);
                    if now >= deadline {
                        buf.overflow = true;
                        break Action::Overflow(std::mem::take(&mut buf.waiters));
                    }
                    let remaining = deadline.saturating_duration_since(now);
                    #[cfg(test)]
                    {
                        self.waiting_for_space.store(true, Ordering::SeqCst);
                        self.blocked_entries.fetch_add(1, Ordering::SeqCst);
                    }
                    let (guard, _timed_out) = self
                        .space
                        .wait_timeout(buf, remaining)
                        .unwrap_or_else(|err| err.into_inner());
                    #[cfg(test)]
                    self.waiting_for_space.store(false, Ordering::SeqCst);
                    buf = guard;
                    continue;
                }
                break if let Some(waiter) = buf.waiters.pop_front() {
                    // R3-H2: a direct hand-off consumes the chunk immediately
                    // (so per-pipe `total` does not grow), but its bytes are
                    // STILL charged against the unified shared budget via a
                    // reservation carried with the chunk until JS conversion.
                    let mut reservation =
                        ChildBufferReservation::with_counter(Some(Arc::clone(&self.shared_total)));
                    if reservation.try_grow(bytes.len()) {
                        Action::Handoff(waiter, reservation)
                    } else {
                        buf.overflow = true;
                        // The popped waiter plus any remaining waiters all
                        // observe the overflow.
                        buf.waiters.push_front(waiter);
                        Action::Overflow(std::mem::take(&mut buf.waiters))
                    }
                } else {
                    let mut reservation =
                        ChildBufferReservation::with_counter(Some(Arc::clone(&self.shared_total)));
                    if reservation.try_grow(bytes.len()) {
                        buf.total = next;
                        buf.chunks.push_back((bytes.to_vec(), reservation));
                        Action::Queued
                    } else {
                        buf.overflow = true;
                        Action::Overflow(std::mem::take(&mut buf.waiters))
                    }
                };
            }
        };
        match action {
            Action::Overflow(waiters) => {
                self.space.notify_all();
                for waiter in waiters {
                    waiter(ReadChunk {
                        bytes: None,
                        overflow: true,
                        reservation: ChildBufferReservation::empty(),
                    });
                }
                PushOutcome::Overflow
            }
            Action::Handoff(waiter, reservation) => {
                waiter(ReadChunk {
                    bytes: Some(bytes.to_vec()),
                    overflow: false,
                    reservation,
                });
                PushOutcome::Delivered
            }
            Action::Queued => PushOutcome::Delivered,
            Action::Aborted => PushOutcome::Aborted,
        }
    }

    /// R9: drop every already-queued chunk immediately, releasing its
    /// `ChildBufferReservation` charge back to `total_buffered` now
    /// instead of when the (possibly detached) child eventually exits.
    fn clear_queued(&self) {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        buf.chunks.clear();
        buf.total = 0;
    }

    fn mark_eof(&self) {
        self.finish_waiters(false);
    }

    fn mark_overflow(&self) {
        self.finish_waiters(true);
    }

    fn finish_waiters(&self, overflow: bool) {
        let waiters = {
            let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
            if overflow {
                buf.overflow = true;
            }
            buf.eof = true;
            // Wake a backpressured reader so it aborts instead of
            // queueing behind a closing pipe.
            buf.closed = true;
            std::mem::take(&mut buf.waiters)
        };
        self.space.notify_all();
        for waiter in waiters {
            waiter(ReadChunk {
                bytes: None,
                overflow,
                reservation: ChildBufferReservation::empty(),
            });
        }
    }

    fn arm(&self, child_overflow: bool, poster: ReadPoster) -> ArmRead {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        if let Some((chunk, reservation)) = buf.chunks.pop_front() {
            // NCP-17: popping decrements the per-pipe buffered total.
            // The shared charge is NOT released here: it travels with
            // the chunk's reservation until JS conversion (R3-H2).
            buf.total = buf.total.saturating_sub(chunk.len());
            drop(buf);
            // Freed queue space may unblock a backpressured reader.
            self.space.notify_all();
            return ArmRead::Ready(ReadChunk {
                bytes: Some(chunk),
                overflow: false,
                reservation,
            });
        }
        if buf.overflow || child_overflow {
            return ArmRead::Ready(ReadChunk {
                bytes: None,
                overflow: true,
                reservation: ChildBufferReservation::empty(),
            });
        }
        if buf.eof {
            return ArmRead::Ready(ReadChunk {
                bytes: None,
                overflow: false,
                reservation: ChildBufferReservation::empty(),
            });
        }
        buf.waiters.push_back(poster);
        ArmRead::Armed
    }
}

// No manual `Drop` for `PipeEnd`: every queued chunk carries a
// `ChildBufferReservation` whose `Drop` releases its shared-budget
// charge exactly once when the pipe (and its chunks) are dropped.

struct ExitInner {
    status: Option<WaitResult>,
    waiters: Vec<WaitPoster>,
}

struct ExitSlot {
    inner: Mutex<ExitInner>,
}

impl ExitSlot {
    fn new() -> Self {
        Self {
            inner: Mutex::new(ExitInner {
                status: None,
                waiters: Vec::new(),
            }),
        }
    }

    fn is_done(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .status
            .is_some()
    }

    fn record(&self, result: WaitResult) {
        let waiters = {
            let mut inner = self.inner.lock().unwrap_or_else(|err| err.into_inner());
            if inner.status.is_some() {
                return;
            }
            inner.status = Some(result.clone());
            std::mem::take(&mut inner.waiters)
        };
        for waiter in waiters {
            waiter(result.clone());
        }
    }

    /// Returns an already-recorded result, or stores `poster` until [`Self::record`].
    fn arm(&self, poster: WaitPoster) -> Option<WaitResult> {
        let mut inner = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(result) = inner.status.clone() {
            return Some(result);
        }
        inner.waiters.push(poster);
        None
    }
}

/// Parent-side stdin handle: a `UnixStream` on Unix (created with
/// [`std::os::unix::net::UnixStream::pair`], 100% safe — no raw fd flag calls),
/// an overlapped named-pipe write end (`OwnedHandle`) on Windows
/// (R5-M1/REV-1/2), and the std `ChildStdin` elsewhere.
#[cfg(unix)]
type StdinHandle = std::os::unix::net::UnixStream;
#[cfg(windows)]
type StdinHandle = OwnedHandle;
#[cfg(not(any(unix, windows)))]
type StdinHandle = ChildStdin;

/// Short-held stdin slot (R3-H1/R3-M1): the mutex is NEVER held across
/// blocking I/O. `write_stdin` takes `handle` out, writes, then puts
/// it back only if `closed` is still false — so `close_stdin`'s
/// decision is race-free and EOF is deterministic. On Windows the
/// writer thread exclusively owns the taken-out pipe handle while
/// writing; `close_stdin` never touches that handle from another
/// thread — it only signals the per-child manual-reset `cancel_event`
/// (see `LiveChild::close_stdin_handles` and `write_stdin_windows`),
/// which the writer itself observes and acts on with `CancelIoEx`.
struct StdinSlot {
    handle: Option<StdinHandle>,
    closed: bool,
}

#[cfg(windows)]
mod win32 {
    //! Exact MSDN Win32 signatures for the cancellable overlapped
    //! stdin pipe (R5-M1/REV-1/2). `vaeljs-lite-core` has no
    //! `windows-sys` dependency, so these are declared directly
    //! against `kernel32`.
    use std::ffi::c_void;

    pub(crate) type HANDLE = *mut c_void;
    pub(crate) type DWORD = u32;
    pub(crate) type BOOL = i32;
    pub(crate) type LPCVOID = *const c_void;
    pub(crate) type LPDWORD = *mut DWORD;
    pub(crate) type LPOVERLAPPED = *mut OVERLAPPED;
    pub(crate) type LPCWSTR = *const u16;

    /// MSDN `SECURITY_ATTRIBUTES`.
    #[repr(C)]
    pub(crate) struct SECURITY_ATTRIBUTES {
        pub n_length: DWORD,
        pub security_descriptor: *mut c_void,
        pub inherit_handle: BOOL,
    }

    /// MSDN `OVERLAPPED` (the `Offset`/`OffsetLow` member of the
    /// anonymous union; `Pointer` aliases the same slot).
    #[repr(C)]
    pub(crate) struct OVERLAPPED {
        pub internal: usize,
        pub internal_high: usize,
        pub offset: DWORD,
        pub offset_low: DWORD,
        pub event: HANDLE,
    }

    impl OVERLAPPED {
        pub(crate) fn zeroed_with_event(event: HANDLE) -> Self {
            Self {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_low: 0,
                event,
            }
        }
    }

    pub(crate) const INVALID_HANDLE_VALUE: HANDLE = usize::MAX as HANDLE;
    /// `FILE_FLAG_OVERLAPPED`.
    pub(crate) const FILE_FLAG_OVERLAPPED: DWORD = 0x4000_0000;
    /// `FILE_FLAG_FIRST_PIPE_INSTANCE`.
    pub(crate) const FILE_FLAG_FIRST_PIPE_INSTANCE: DWORD = 0x0008_0000;
    /// `PIPE_ACCESS_OUTBOUND`.
    pub(crate) const PIPE_ACCESS_OUTBOUND: DWORD = 0x0000_0002;
    /// `PIPE_TYPE_BYTE`.
    pub(crate) const PIPE_TYPE_BYTE: DWORD = 0x0000_0000;
    /// `PIPE_WAIT`.
    pub(crate) const PIPE_WAIT: DWORD = 0x0000_0000;
    /// `PIPE_REJECT_REMOTE_CLIENTS`.
    pub(crate) const PIPE_REJECT_REMOTE_CLIENTS: DWORD = 0x0000_0008;
    /// `ERROR_ACCESS_DENIED`.
    pub(crate) const ERROR_ACCESS_DENIED: DWORD = 5;
    /// `ERROR_PIPE_BUSY`.
    pub(crate) const ERROR_PIPE_BUSY: DWORD = 231;
    /// `GENERIC_READ`.
    pub(crate) const GENERIC_READ: DWORD = 0x8000_0000;
    /// `OPEN_EXISTING`.
    pub(crate) const OPEN_EXISTING: DWORD = 3;
    /// `FILE_ATTRIBUTE_NORMAL`.
    pub(crate) const FILE_ATTRIBUTE_NORMAL: DWORD = 0x80;
    /// `ERROR_IO_PENDING`.
    pub(crate) const ERROR_IO_PENDING: DWORD = 997;
    /// `WAIT_OBJECT_0`.
    pub(crate) const WAIT_OBJECT_0: DWORD = 0;
    /// `INFINITE`.
    pub(crate) const INFINITE: DWORD = 0xFFFF_FFFF;

    #[link(name = "kernel32")]
    #[allow(unsafe_code)]
    unsafe extern "system" {
        /// MSDN `CreateNamedPipeW`.
        pub(crate) fn CreateNamedPipeW(
            name: LPCWSTR,
            open_mode: DWORD,
            pipe_mode: DWORD,
            max_instances: DWORD,
            out_buffer_size: DWORD,
            in_buffer_size: DWORD,
            default_time_out: DWORD,
            security_attributes: *mut SECURITY_ATTRIBUTES,
        ) -> HANDLE;
        /// MSDN `CreateFileW`.
        pub(crate) fn CreateFileW(
            file_name: LPCWSTR,
            desired_access: DWORD,
            share_mode: DWORD,
            security_attributes: *mut SECURITY_ATTRIBUTES,
            creation_disposition: DWORD,
            flags_and_attributes: DWORD,
            template_file: HANDLE,
        ) -> HANDLE;
        /// MSDN `CreateEventW`.
        pub(crate) fn CreateEventW(
            event_attributes: *mut SECURITY_ATTRIBUTES,
            manual_reset: BOOL,
            initial_state: BOOL,
            name: LPCWSTR,
        ) -> HANDLE;
        /// MSDN `SetEvent`.
        pub(crate) fn SetEvent(event: HANDLE) -> BOOL;
        /// MSDN `WriteFile`.
        pub(crate) fn WriteFile(
            file: HANDLE,
            buffer: LPCVOID,
            bytes_to_write: DWORD,
            bytes_written: LPDWORD,
            overlapped: LPOVERLAPPED,
        ) -> BOOL;
        /// MSDN `GetOverlappedResult`.
        pub(crate) fn GetOverlappedResult(
            file: HANDLE,
            overlapped: LPOVERLAPPED,
            transferred: LPDWORD,
            wait: BOOL,
        ) -> BOOL;
        /// MSDN `CancelIoEx`.
        pub(crate) fn CancelIoEx(file: HANDLE, overlapped: LPOVERLAPPED) -> BOOL;
        /// MSDN `WaitForMultipleObjects`.
        pub(crate) fn WaitForMultipleObjects(
            count: DWORD,
            handles: *const HANDLE,
            wait_all: BOOL,
            milliseconds: DWORD,
        ) -> DWORD;
        /// MSDN `WaitForSingleObject`.
        pub(crate) fn WaitForSingleObject(handle: HANDLE, milliseconds: DWORD) -> DWORD;
        /// MSDN `GetLastError`.
        pub(crate) fn GetLastError() -> DWORD;
        /// MSDN `CloseHandle`.
        #[allow(dead_code)]
        pub(crate) fn CloseHandle(handle: HANDLE) -> BOOL;
        /// MSDN `LocalFree`.
        pub(crate) fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    #[link(name = "advapi32")]
    #[allow(unsafe_code)]
    unsafe extern "system" {
        /// MSDN `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
        pub(crate) fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: LPCWSTR,
            string_revision: DWORD,
            security_descriptor: *mut *mut c_void,
            security_descriptor_length: *mut DWORD,
        ) -> BOOL;
    }
}

#[cfg(windows)]
fn win_handle_is_invalid(handle: win32::HANDLE) -> bool {
    handle.is_null() || handle == win32::INVALID_HANDLE_VALUE
}

/// Creates a manual-reset, initially non-signaled event (per-child
/// `cancel_event` or a per-chunk overlapped I/O event), RAII-wrapped
/// in an [`OwnedHandle`] so it closes exactly once on drop.
#[cfg(windows)]
fn create_manual_event() -> io::Result<OwnedHandle> {
    #[allow(unsafe_code)]
    let handle = unsafe {
        win32::CreateEventW(
            std::ptr::null_mut(),
            1, // bManualReset = TRUE (level-triggered: never missed)
            0, // bInitialState = FALSE (non-signaled)
            std::ptr::null(),
        )
    };
    if win_handle_is_invalid(handle) {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: `handle` is a fresh event owned solely by us.
        #[allow(unsafe_code)]
        Ok(unsafe { OwnedHandle::from_raw_handle(handle as _) })
    }
}

/// RAII owner of an SDDL security descriptor (`LocalFree` on drop).
#[cfg(windows)]
struct DescriptorGuard(*mut std::ffi::c_void);

#[cfg(windows)]
impl Drop for DescriptorGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: descriptor allocated by
            // `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
            #[allow(unsafe_code)]
            unsafe {
                win32::LocalFree(self.0);
            }
        }
    }
}

/// Builds an owner-only DACL descriptor (`D:P(A;;GA;;;OW)`), failing
/// closed if conversion fails or returns null.
#[cfg(windows)]
fn owner_only_descriptor() -> io::Result<DescriptorGuard> {
    let mut sddl: Vec<u16> = "D:P(A;;GA;;;OW)".encode_utf16().collect();
    sddl.push(0);
    let mut descriptor: *mut std::ffi::c_void = std::ptr::null_mut();
    // SDDL_REVISION_1 = 1.
    // SAFETY: `sddl` is NUL-terminated; `descriptor` receives an owned
    // security descriptor (freed with `LocalFree` by the guard).
    #[allow(unsafe_code)]
    let converted = unsafe {
        win32::ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &raw mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if converted == 0 || descriptor.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(DescriptorGuard(descriptor))
}

/// Creates the R5-M1/R6 Windows stdin pipe: a unique local named pipe
/// whose server (parent write) end is `FILE_FLAG_OVERLAPPED` and
/// non-inheritable, plus the client read end handed to the child as
/// its stdin (duplicated as inheritable by
/// `Stdio::from(OwnedHandle)` during `Command::spawn`). Returns
/// `(parent_write_end, child_read_end)`.
#[cfg(windows)]
fn create_windows_stdin_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    // Owner-only DACL, held for the whole creation loop and freed by
    // the guard on every exit path; failing closed never falls back
    // to a default (world-accessible) descriptor.
    let descriptor = owner_only_descriptor()?;
    let mut last_err: Option<io::Error> = None;
    for _ in 0..16 {
        // 128-bit CSPRNG suffix: unpredictable pipe name (no
        // sequential counter another local process can pre-create
        // to squat or intercept the pipe).
        let random = vaeljs_std::crypto::envelope::random_bytes(16)
            .map_err(|_| io::Error::other("stdin pipe CSPRNG failed"))?;
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let name = format!(
            r"\\.\pipe\vael-lite-stdin-{}-{}",
            std::process::id(),
            suffix
        );
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut server_attrs = win32::SECURITY_ATTRIBUTES {
            n_length: std::mem::size_of::<win32::SECURITY_ATTRIBUTES>() as u32,
            security_descriptor: descriptor.0,
            inherit_handle: 0,
        };
        #[allow(unsafe_code)]
        let server = unsafe {
            win32::CreateNamedPipeW(
                wide.as_ptr(),
                win32::PIPE_ACCESS_OUTBOUND
                    | win32::FILE_FLAG_OVERLAPPED
                    | win32::FILE_FLAG_FIRST_PIPE_INSTANCE,
                win32::PIPE_TYPE_BYTE | win32::PIPE_WAIT | win32::PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65536,
                65536,
                0,
                &raw mut server_attrs,
            )
        };
        if win_handle_is_invalid(server) {
            // E.g. a name collision (`FILE_FLAG_FIRST_PIPE_INSTANCE`):
            // retry with a fresh random name.
            last_err = Some(io::Error::last_os_error());
            continue;
        }
        // SAFETY: `server` is fresh and exclusively owned here; the
        // `OwnedHandle` closes it exactly once on drop (including
        // the retry path below).
        #[allow(unsafe_code)]
        let server = unsafe { OwnedHandle::from_raw_handle(server as _) };
        // Open the child read end with null security attributes
        // (non-inheritable here; `Stdio::from(OwnedHandle)`
        // duplicates it as inheritable during `Command::spawn`).
        #[allow(unsafe_code)]
        let client = unsafe {
            win32::CreateFileW(
                wide.as_ptr(),
                win32::GENERIC_READ,
                0,
                std::ptr::null_mut(),
                win32::OPEN_EXISTING,
                win32::FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if win_handle_is_invalid(client) {
            let err = io::Error::last_os_error();
            let code = err.raw_os_error().unwrap_or(0) as u32;
            // Close the server handle cleanly (RAII drop) before
            // retrying with a fresh random name.
            drop(server);
            if code == win32::ERROR_PIPE_BUSY || code == win32::ERROR_ACCESS_DENIED {
                last_err = Some(err);
                continue;
            }
            return Err(err);
        }
        // SAFETY: `client` is fresh and exclusively owned here.
        #[allow(unsafe_code)]
        let client = unsafe { OwnedHandle::from_raw_handle(client as _) };
        return Ok((server, client));
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("stdin pipe creation failed")))
}

/// Error code rejected by [`canonical_kill_signal`] for unknown names.
pub(crate) const ERR_UNKNOWN_SIGNAL: &str = "ERR_UNKNOWN_SIGNAL";

/// Maps a requested kill signal to its canonical `&'static str` name.
///
/// Zero heap allocation: the allowlist is a fixed table of string
/// literals covering every standard Node signal name (Linux, BSD, and
/// Windows tables unioned), and the returned name is one of those
/// literals. `None` (no signal requested) defaults to `"SIGTERM"`,
/// matching Node's `child.kill()` default. Unknown names are rejected
/// with [`ERR_UNKNOWN_SIGNAL`] at this Rust boundary as defence in
/// depth behind the JS validation in `child_process.js`.
pub(crate) fn canonical_kill_signal(signal: Option<&str>) -> Result<&'static str, &'static str> {
    const SIGNALS: &[&str] = &[
        "SIGHUP",
        "SIGINT",
        "SIGQUIT",
        "SIGILL",
        "SIGTRAP",
        "SIGABRT",
        "SIGIOT",
        "SIGBUS",
        "SIGFPE",
        "SIGKILL",
        "SIGUSR1",
        "SIGSEGV",
        "SIGUSR2",
        "SIGPIPE",
        "SIGALRM",
        "SIGTERM",
        "SIGCHLD",
        "SIGCLD",
        "SIGSTKFLT",
        "SIGCONT",
        "SIGSTOP",
        "SIGTSTP",
        "SIGTTIN",
        "SIGTTOU",
        "SIGURG",
        "SIGXCPU",
        "SIGXFSZ",
        "SIGVTALRM",
        "SIGPROF",
        "SIGWINCH",
        "SIGIO",
        "SIGPOLL",
        "SIGLOST",
        "SIGPWR",
        "SIGSYS",
        "SIGINFO",
        "SIGEMT",
        "SIGBREAK",
    ];
    match signal {
        None => Ok("SIGTERM"),
        Some(name) => SIGNALS
            .iter()
            .copied()
            .find(|candidate| *candidate == name)
            .ok_or(ERR_UNKNOWN_SIGNAL),
    }
}

pub(crate) struct LiveChild {
    child: Mutex<Option<Child>>,
    stdin: Mutex<StdinSlot>,
    stdout: Option<Arc<PipeEnd>>,
    stderr: Option<Arc<PipeEnd>>,
    exit: Arc<ExitSlot>,
    kill_flag: AtomicBool,
    killed: AtomicBool,
    /// Requested kill signal (first kill wins). On Windows a host kill is
    /// `TerminateProcess`, whose exit status carries no OS signal, so the
    /// exit reports this recorded signal with a `null` code — matching
    /// Node.js on Windows (`code: null, signal: killSignal`).
    kill_signal: Mutex<Option<&'static str>>,
    overflow: AtomicBool,
    unref: AtomicBool,
    /// SEC-H4.3: at most one native stdin-writer thread per child.
    stdin_write_inflight: AtomicBool,
    /// R3-M3/R3-H1: fast poll mirror of `StdinSlot.closed` for a writer
    /// holding the taken-out handle; the slot flag under the mutex is
    /// authoritative when the writer returns the handle.
    stdin_closed: AtomicBool,
    /// R5-M1/REV-1/2 (Windows): per-child manual-reset cancel event.
    /// `close_stdin` only `SetEvent`s it (level-triggered, so a cancel
    /// issued before `WriteFile` starts is never missed); the writer
    /// thread — sole owner of the pipe handle while writing — observes
    /// it via `WaitForMultipleObjects` and cancels its own overlapped
    /// I/O. The `OwnedHandle` drops only when `LiveChild` drops, after
    /// every writer thread holding `Arc<LiveChild>` has finished.
    #[cfg(windows)]
    cancel_event: Option<OwnedHandle>,
    op_ids: Mutex<Vec<u64>>,
}

impl LiveChild {
    /// Records the first successful kill signal; later kill requests
    /// keep the originally reported signal (the one that terminated the
    /// child). Zero allocation: canonical names are `&'static str`.
    fn record_kill_signal(&self, signal: &'static str) {
        let mut guard = self
            .kill_signal
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if guard.is_none() {
            *guard = Some(signal);
        }
    }

    fn kill_signal_snapshot(&self) -> Option<&'static str> {
        *self
            .kill_signal
            .lock()
            .unwrap_or_else(|err| err.into_inner())
    }

    /// Delivers a kill to a LIVE child and, only on success, records
    /// the canonical signal (first successful kill wins).
    ///
    /// Coordinates with the waiter under the child mutex: a child that
    /// already exited is detected via `try_wait()` first and its exit
    /// is recorded WITHOUT the new signal; the signal is recorded only
    /// after `kill()` returns `Ok(())` on a still-live child.
    /// Returns `true` iff the kill was delivered to a live child.
    fn deliver_kill(&self, canonical: &'static str) -> bool {
        let mut guard = self.child.lock().unwrap_or_else(|err| err.into_inner());
        let Some(proc) = guard.as_mut() else {
            return false;
        };
        match proc.try_wait() {
            Ok(Some(status)) => {
                let overflow = self.overflow.load(Ordering::Acquire);
                let recorded = self.kill_signal_snapshot();
                drop(guard.take());
                drop(guard);
                self.exit
                    .record(wait_from_status(status, overflow, recorded));
                false
            }
            Ok(None) => {
                if proc.kill().is_ok() {
                    self.record_kill_signal(canonical);
                    // Rev #1: set `kill_flag` while still holding the
                    // child lock, immediately after delivery, so the
                    // waiter can never preempt this kill with SIGKILL
                    // between the flag store and the kill itself.
                    self.kill_flag.store(true, Ordering::Release);
                    true
                } else {
                    false
                }
            }
            Err(_) => false,
        }
    }

    fn take_child(&self) -> Option<Child> {
        self.child
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take()
    }

    /// R8: wake every backpressured reader thread on BOTH pipes at once.
    /// `mark_eof` sets `closed` and notifies `space`, so a thread parked
    /// in `PipeEnd::push` aborts immediately, drops its
    /// `Arc<LiveChild>`/`Arc<PipeEnd>`, and releases its queued chunks'
    /// shared-budget reservations — instead of leaking the OS thread,
    /// its pipe FDs, and `total_buffered` bytes forever (or deadlocking
    /// `LiteChildTable::drop`'s `JoinHandle::join`). Every
    /// kill/timeout/overflow/release/detach/drop teardown path calls
    /// this (queued chunks stay poppable by JS via `arm`).
    fn close_pipes(&self) {
        if let Some(pipe) = &self.stdout {
            pipe.mark_eof();
        }
        if let Some(pipe) = &self.stderr {
            pipe.mark_eof();
        }
    }

    /// SEC-H1: detach an `unref()`ed child on shutdown (NCP-19). Called
    /// ONLY from drop paths when `unref == true`: the process keeps
    /// running, the `Child` slot is left in place so the waiter thread
    /// keeps polling and reaps it normally if it exits while this
    /// process lives, and the reader/waiter `JoinHandle`s are dropped
    /// (detached) by the table instead of joined.
    ///
    /// R9 clarification: `close_pipes()` wakes any reader thread parked
    /// in `PipeEnd::push`'s backpressured `Condvar` wait immediately
    /// (0 ms), and clearing the queued chunks releases their
    /// `ChildBufferReservation` bytes back to `total_buffered`
    /// immediately rather than waiting for the detached child to exit.
    /// A detached `unref()`'d child whose stdout/stderr pipe stays
    /// quiet, however, keeps its standard blocking
    /// `std::process::ChildStdout`/`ChildStderr` reader thread until
    /// the detached child closes stdout/stderr or exits: std
    /// `ChildStdout` has no portable cross-OS read-abort without
    /// replacing the pipes with async/OVERLAPPED stdout/stderr. The R8
    /// regression — a backpressured `Condvar` reader staying stuck
    /// even AFTER child exit — is completely closed by the
    /// `close_pipes()` wake, and queued bytes are released
    /// immediately by the clear below.
    fn detach_on_drop(&self) {
        // R8/M2: close both pipes so a backpressured reader thread on an
        // `unref()`'d child wakes and exits instead of leaking the OS
        // thread, pipe FDs, and `maxBuffer` bytes on table drop (matching
        // Core's `detach_on_drop`). The process itself is NOT killed:
        // std `Child` drop never kills, and the waiter thread holding
        // `Arc<LiveChild>` keeps the slot (and eventual reap) alive after
        // the table releases its reference.
        self.close_pipes();
        // R9: release already-queued buffered bytes immediately (their
        // reservations drop with the chunks). `close_pipes()` has set
        // `closed`, so a racing reader push aborts rather than queuing
        // new chunks behind this clear.
        if let Some(pipe) = &self.stdout {
            pipe.clear_queued();
        }
        if let Some(pipe) = &self.stderr {
            pipe.clear_queued();
        }
    }

    /// R3-H1/R3-M1 + R5-M1/REV-1/2: signal closure, then lock the slot
    /// (never a non-blocking lock attempt) for a short critical section,
    /// mark it closed, and take & drop the handle if idle. A writer
    /// holding the taken-out handle polls `stdin_closed` (Unix, 25 ms
    /// write timeout) or waits on the manual-reset `cancel_event`
    /// (Windows) and cancels its own overlapped I/O; when it returns,
    /// the slot's `closed` flag makes it drop the handle (EOF) instead
    /// of restoring it — no lost wakeup. On Windows this path NEVER
    /// closes or touches the pipe handle from another thread and NEVER
    /// calls `CancelIoEx` on a possibly-reused handle: it only
    /// `SetEvent`s the level-triggered cancel event (O(1), non-blocking,
    /// and effective even 1 ns before `WriteFile` starts).
    fn close_stdin_handles(&self) {
        self.stdin_closed.store(true, Ordering::Release);
        {
            let mut slot = self.stdin.lock().unwrap_or_else(|err| err.into_inner());
            slot.closed = true;
            drop(slot.handle.take());
        }
        #[cfg(windows)]
        if let Some(event) = &self.cancel_event {
            #[allow(unsafe_code)]
            unsafe {
                win32::SetEvent(event.as_raw_handle() as win32::HANDLE);
            }
        }
    }

    /// Kill and reap. The child mutex is released before `Child::wait`.
    ///
    /// SEC-H1: this ALWAYS kills, reaps, and records the exit — even for
    /// `unref()`ed / `detached: true` children — whenever it is reached
    /// via explicit `child.kill()`, `timeout`, `AbortSignal`, or
    /// `maxBuffer` overflow. Detachment happens only in drop paths.
    fn kill_and_reap(&self) {
        self.kill_flag.store(true, Ordering::Release);
        self.killed.store(true, Ordering::Release);
        // Wake a reader blocked on stdio backpressure (NCP-17) so it
        // aborts instead of holding its chunk forever. Queued chunks
        // remain poppable by JS (`arm` drains the queue before EOF).
        self.close_pipes();
        let Some(mut child) = self.take_child() else {
            return;
        };
        // Sec L2: check for an already-exited child first — a natural
        // exit is NEVER attributed the SIGKILL below.
        match child.try_wait() {
            Ok(Some(status)) => {
                self.exit.record(wait_from_status(
                    status,
                    self.overflow.load(Ordering::Acquire),
                    self.kill_signal_snapshot(),
                ));
                return;
            }
            Ok(None) => {}
            Err(_) => {
                self.exit.record(wait_io_error());
                return;
            }
        }
        // Record SIGKILL only after a successful kill of a live child
        // (a first successful user kill already recorded wins).
        if child.kill().is_ok() {
            self.record_kill_signal("SIGKILL");
        }
        match child.wait() {
            Ok(status) => self.exit.record(wait_from_status(
                status,
                self.overflow.load(Ordering::Acquire),
                self.kill_signal_snapshot(),
            )),
            Err(_) => self.exit.record(wait_io_error()),
        }
    }

    fn request_kill(&self, signal: Option<&str>) -> Result<bool, &'static str> {
        // Sec M1: canonicalize through the zero-allocation allowlist
        // first; unknown names reject with ERR_UNKNOWN_SIGNAL here too.
        let canonical = canonical_kill_signal(signal)?;
        if self.exit.is_done() {
            return Ok(false);
        }
        // Rev #1: deliver FIRST. `deliver_kill` locks the child, checks
        // `try_wait()`, kills, records `Some(canonical)`, and sets
        // `kill_flag` while holding the lock — setting `kill_flag`
        // before it would let the waiter preempt `SIGTERM` with
        // `SIGKILL` (or take the child so this kill returns `false`).
        // R3-H1/Sec L2: the signal is recorded only if kill succeeds
        // on a still-live child (never for an already-exited child).
        let delivered = self.deliver_kill(canonical);
        self.killed.store(true, Ordering::Release);
        // Wake a backpressured reader (NCP-17); see `kill_and_reap`.
        self.close_pipes();
        Ok(delivered)
    }

    fn cancel_io(&self) {
        self.kill_flag.store(true, Ordering::Release);
        self.close_pipes();
        if !self.exit.is_done() {
            self.exit.record(WaitResult {
                status: None,
                signal: None,
                error_code: Some("ECHILD"),
                error_message: Some("child process closed".to_owned()),
            });
        }
    }
}

impl Drop for LiveChild {
    fn drop(&mut self) {
        // R3-H1: detach on drop only when `unref && !killed`. An
        // explicitly killed child is always killed + reaped here.
        if self.unref.load(Ordering::Acquire) && !self.killed.load(Ordering::Acquire) {
            // NCP-19: detached children are left running, never killed.
            let _ = self
                .child
                .get_mut()
                .unwrap_or_else(|err| err.into_inner())
                .take();
            self.close_stdin_handles();
            self.cancel_io();
            return;
        }
        self.kill_and_reap();
        self.close_stdin_handles();
        self.cancel_io();
    }
}

/// Per-runtime streaming child table. `Drop` kills, reaps, and joins leftovers.
pub(crate) struct LiteChildTable {
    next_id: u32,
    children: HashMap<u32, Arc<LiveChild>>,
    /// Reader/waiter handles tagged by child id (SEC-H1): teardown joins
    /// only ref'd children's threads and detaches unref'd ones.
    threads: Vec<(u32, JoinHandle<()>)>,
    /// Isolate-wide buffered child-stdio bytes (NCP-10).
    total_buffered: Arc<AtomicUsize>,
    /// In-flight async `execFile` operations on dedicated threads (NCP-05).
    exec_inflight: Arc<AtomicUsize>,
}

/// RAII reservation of one shared `execFile` slot (R3-H3). Dropping the
/// guard decrements `exec_inflight`, so a failed `create_promise`, a
/// failed thread spawn, or future drop always releases the slot.
pub(crate) struct ExecSlotGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for ExecSlotGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Default for LiteChildTable {
    fn default() -> Self {
        Self {
            next_id: 1,
            children: HashMap::new(),
            threads: Vec::new(),
            total_buffered: Arc::new(AtomicUsize::new(0)),
            exec_inflight: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Drop for LiteChildTable {
    fn drop(&mut self) {
        // SEC-H1: detach only unref'd children; cleanly kill + reap every
        // ref'd child and join its threads. Never skip joining ref'd
        // threads just because another child was unref'd.
        let mut detached_ids: Vec<u32> = Vec::new();
        for (id, child) in self.children.drain() {
            // R3-H1+M3: detach only `unref && !killed`. Ref'd (and
            // explicitly killed) children are killed FIRST — that
            // unblocks any writer blocked on a full pipe — then stdin
            // closure is signaled under the slot lock and idle handles
            // dropped, so joins below cannot deadlock.
            if is_unref(&child) && !child.killed.load(Ordering::Acquire) {
                detached_ids.push(id);
                child.detach_on_drop();
                child.close_stdin_handles();
            } else {
                child.kill_and_reap();
                child.close_stdin_handles();
            }
        }
        for (id, handle) in self.threads.drain(..) {
            if detached_ids.contains(&id) {
                // Detach: dropping the handle without joining lets the
                // reader/waiter threads finish with the surviving child.
                drop(handle);
            } else {
                let _ = handle.join();
            }
        }
    }
}

impl LiteChildTable {
    pub(crate) fn start(
        &mut self,
        program: &str,
        args: &[String],
        opts: &SpawnOptions,
    ) -> Result<SpawnStart, SpawnStartError> {
        validate_spawn_inputs(program, args, opts).map_err(SpawnStartError::Validation)?;
        // SEC-H4.2: ONE shared 256-slot cap across streaming spawn and
        // async `execFile` (`children + exec_inflight`).
        if self.children.len() + self.exec_inflight.load(Ordering::Acquire)
            >= MAX_STREAMING_CHILDREN
        {
            return Err(SpawnStartError::Failed {
                code: "EMFILE",
                message: "too many child processes".to_owned(),
            });
        }
        let resolved = resolve_program_for_spawn(program, opts).map_err(spawn_core_error)?;
        let mut cmd = std::process::Command::new(&resolved);
        cmd.args(args);
        if let Some(cwd) = &opts.cwd {
            cmd.current_dir(cwd);
        }
        if opts.clear_env {
            cmd.env_clear();
        }
        if let Some(env) = &opts.env {
            for (key, val) in env {
                cmd.env(key, val);
            }
        }
        // NCP-01: privilege-drop/identity options (Unix only).
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            if let Some(uid) = opts.uid {
                cmd.uid(uid);
            }
            if let Some(gid) = opts.gid {
                cmd.gid(gid);
            }
            if let Some(argv0) = &opts.argv0 {
                cmd.arg0(argv0);
            }
        }
        // R3-H1 (Unix): the child's piped stdin is a safe
        // `UnixStream::pair()` (no raw fd flag calls — the variadic
        // ABI for those is UB on Apple Silicon). The parent end gets a
        // 25 ms write timeout, identical to
        // `vaeljs_node_core::child_process`, so `write_stdin` polls
        // closure instead of blocking forever on a full pipe.
        #[cfg(unix)]
        let mut stdin_handle: Option<StdinHandle> = None;
        #[cfg(unix)]
        if opts.stdin_mode == StdioMode::Pipe {
            use std::os::fd::OwnedFd;
            use std::os::unix::net::UnixStream;
            match UnixStream::pair() {
                Ok((parent_end, child_end)) => {
                    if let Err(err) = parent_end.set_write_timeout(Some(Duration::from_millis(25)))
                    {
                        return Err(SpawnStartError::Failed {
                            code: io_code(&err),
                            message: "failed to spawn child process".to_owned(),
                        });
                    }
                    cmd.stdin(Stdio::from(OwnedFd::from(child_end)));
                    stdin_handle = Some(parent_end);
                }
                Err(err) => {
                    return Err(SpawnStartError::Failed {
                        code: io_code(&err),
                        message: "failed to spawn child process".to_owned(),
                    });
                }
            }
        } else {
            cmd.stdin(opts.stdin_mode.to_std());
        }
        // R5-M1/REV-1/2 (Windows): piped stdin is an overlapped named
        // pipe (unique per child) so writes are cancellable race-free
        // via the per-child manual-reset `cancel_event` — see
        // `create_windows_stdin_pipe` / `write_stdin_windows`. The
        // server write end is non-inheritable; only the client read
        // end is inheritable and becomes the child's stdin.
        #[cfg(windows)]
        let mut win_stdin_handle: Option<StdinHandle> = None;
        #[cfg(windows)]
        let mut win_cancel_event: Option<OwnedHandle> = None;
        #[cfg(windows)]
        if opts.stdin_mode == StdioMode::Pipe {
            match create_windows_stdin_pipe() {
                Ok((parent_end, child_end)) => match create_manual_event() {
                    Ok(event) => {
                        cmd.stdin(Stdio::from(child_end));
                        win_stdin_handle = Some(parent_end);
                        win_cancel_event = Some(event);
                    }
                    Err(err) => {
                        return Err(SpawnStartError::Failed {
                            code: io_code(&err),
                            message: "failed to spawn child process".to_owned(),
                        });
                    }
                },
                Err(err) => {
                    return Err(SpawnStartError::Failed {
                        code: io_code(&err),
                        message: "failed to spawn child process".to_owned(),
                    });
                }
            }
        } else {
            cmd.stdin(opts.stdin_mode.to_std());
        }
        #[cfg(not(any(unix, windows)))]
        cmd.stdin(opts.stdin_mode.to_std());
        cmd.stdout(opts.stdout_mode.to_std());
        cmd.stderr(opts.stderr_mode.to_std());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                return Err(SpawnStartError::Failed {
                    code: io_code(&err),
                    message: "failed to spawn child process".to_owned(),
                });
            }
        };
        // Drop `cmd` so the parent never retains the child-side stdin fd.
        drop(cmd);
        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        #[cfg(unix)]
        let stdin = stdin_handle;
        #[cfg(windows)]
        let stdin = win_stdin_handle;
        #[cfg(not(any(unix, windows)))]
        let stdin = child.stdin.take();
        let max_buffer = opts.max_buffer;
        let stdout_pipe = if opts.stdout_mode == StdioMode::Pipe {
            Some(Arc::new(PipeEnd::new(Arc::clone(&self.total_buffered))))
        } else {
            None
        };
        let stderr_pipe = if opts.stderr_mode == StdioMode::Pipe {
            Some(Arc::new(PipeEnd::new(Arc::clone(&self.total_buffered))))
        } else {
            None
        };
        // NCP-12: reap finished thread handles opportunistically instead
        // of retaining three JoinHandles per child forever.
        self.threads.retain(|(_, handle)| !handle.is_finished());
        let id = self.alloc_id();
        let live = Arc::new(LiveChild {
            child: Mutex::new(Some(child)),
            stdin: Mutex::new(StdinSlot {
                handle: stdin,
                closed: false,
            }),
            #[cfg(windows)]
            cancel_event: win_cancel_event,
            stdout: stdout_pipe.clone(),
            stderr: stderr_pipe.clone(),
            exit: Arc::new(ExitSlot::new()),
            kill_flag: AtomicBool::new(false),
            killed: AtomicBool::new(false),
            kill_signal: Mutex::new(None),
            overflow: AtomicBool::new(false),
            unref: AtomicBool::new(false),
            stdin_write_inflight: AtomicBool::new(false),
            stdin_closed: AtomicBool::new(false),
            op_ids: Mutex::new(Vec::new()),
        });
        if let (Some(reader), Some(pipe)) = (stdout, stdout_pipe) {
            self.threads.push((
                id,
                spawn_reader(reader, pipe, Arc::clone(&live), max_buffer),
            ));
        }
        if let (Some(reader), Some(pipe)) = (stderr, stderr_pipe) {
            self.threads.push((
                id,
                spawn_reader(reader, pipe, Arc::clone(&live), max_buffer),
            ));
        }
        self.threads
            .push((id, spawn_waiter(Arc::clone(&live), opts.timeout_ms)));
        self.children.insert(id, live);
        Ok(SpawnStart { id, pid })
    }

    pub(crate) fn get(&self, id: u32) -> Option<Arc<LiveChild>> {
        self.children.get(&id).cloned()
    }

    pub(crate) fn kill(&self, id: u32, signal: Option<&str>) -> Result<bool, &'static str> {
        // Sec M1-residual: validate `canonical_kill_signal` BEFORE
        // looking up the child (matching Core), so an unknown signal
        // rejects even for a missing id and never touches the table.
        let _canonical = canonical_kill_signal(signal)?;
        let Some(child) = self.children.get(&id) else {
            return Ok(false);
        };
        child.request_kill(signal)
    }

    pub(crate) fn release(&mut self, id: u32) {
        // R5-H1: NEVER evict a live (non-exited) child from the table
        // without killing it — that would bypass the 256-slot cap.
        // A killed-but-not-yet-reaped child is synchronously reaped
        // first; a live child that was never killed refuses release
        // entirely (no-op), so a spoofed/malicious JS call can never
        // evict an active process from the cap.
        let Some(child) = self.children.get(&id).cloned() else {
            return;
        };
        if !child.exit.is_done() {
            if child.killed.load(Ordering::Acquire) {
                child.kill_and_reap();
            } else {
                return;
            }
        }
        // R8/H1: wake any reader thread still backpressured on an unread
        // pipe BEFORE evicting the table entry, so it drops its
        // `Arc<LiveChild>`/`Arc<PipeEnd>`, releases `total_buffered`, and
        // its `JoinHandle` can finish — instead of leaking the thread/FDs/
        // budget forever or deadlocking a later table-drop join. Covers
        // the already-exited case above, where no kill path ran.
        child.close_pipes();
        self.children.remove(&id);
        self.threads.retain(|(_, handle)| !handle.is_finished());
    }

    /// Reserves one in-flight slot for async `execFile` (NCP-05,
    /// SEC-H4.2/R3-H2): the slot counts against the shared
    /// `children + exec_inflight <= MAX_STREAMING_CHILDREN` cap.
    /// Output bytes are not pre-reserved; `execFile` passes
    /// [`Self::total_budget`] into `spawn_sync_with_budget`, whose
    /// readers charge ACTUAL retained bytes against the same 64 MiB
    /// counter streaming pipes use.
    pub(crate) fn try_acquire_exec_slot(&self) -> Option<ExecSlotGuard> {
        let mut current = self.exec_inflight.load(Ordering::Acquire);
        loop {
            if self.children.len() + current >= MAX_STREAMING_CHILDREN {
                return None;
            }
            match self.exec_inflight.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(ExecSlotGuard {
                        counter: Arc::clone(&self.exec_inflight),
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }

    /// The ONE shared 64 MiB budget counter (`total_buffered`) charged
    /// by both streaming pipes and synchronous `execFile` readers.
    pub(crate) fn total_budget(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.total_buffered)
    }

    fn alloc_id(&mut self) -> u32 {
        let start = self.next_id;
        loop {
            let candidate = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            if self.next_id == 0 {
                self.next_id = 1;
            }
            if candidate != 0 && !self.children.contains_key(&candidate) {
                return candidate;
            }
            if self.next_id == start {
                return candidate.max(1);
            }
        }
    }
}

/// Arm a stdout (`1`) or stderr (`2`) pull. Does not block.
///
/// When data is already buffered the poster is dropped and the chunk is
/// returned so the host can post the completion itself. Otherwise the reader
/// thread invokes `poster`, which must enqueue a reactor completion.
pub(crate) fn arm_read(child: &LiveChild, which: u8, poster: ReadPoster) -> ArmRead {
    let pipe = match which {
        1 => child.stdout.as_ref(),
        2 => child.stderr.as_ref(),
        _ => None,
    };
    let Some(pipe) = pipe else {
        return ArmRead::Ready(ReadChunk {
            bytes: None,
            overflow: false,
            reservation: ChildBufferReservation::empty(),
        });
    };
    pipe.arm(child.overflow.load(Ordering::Acquire), poster)
}

/// Arm an exit wait. Does not block.
///
/// `Some` means the child has already exited and the poster was not stored.
pub(crate) fn arm_wait(child: &LiveChild, poster: WaitPoster) -> Option<WaitResult> {
    child.exit.arm(poster)
}

/// RAII holder for the single native stdin-writer slot (SEC-H4.3/R3-H3).
/// The guard is moved into the writer-thread closure, so its `Drop`
/// always clears `stdin_write_inflight` — including when `create_promise`
/// or the thread spawn fails before the closure ever runs — and
/// `child.stdin` can never wedge permanently at `EAGAIN`.
pub(crate) struct StdinWriteGuard {
    child: Arc<LiveChild>,
}

impl Drop for StdinWriteGuard {
    fn drop(&mut self) {
        self.child
            .stdin_write_inflight
            .store(false, Ordering::Release);
    }
}

/// SEC-H4.3: acquire the single native stdin-writer slot for `child`.
/// Returns `None` when a writer is already in flight — concurrent
/// `host.childStdinWrite` calls must reject (`EAGAIN`) instead of
/// spawning unbounded OS threads behind a non-reading child.
pub(crate) fn try_acquire_stdin_write(child: &Arc<LiveChild>) -> Option<StdinWriteGuard> {
    if child.stdin_write_inflight.swap(true, Ordering::AcqRel) {
        None
    } else {
        Some(StdinWriteGuard {
            child: Arc::clone(child),
        })
    }
}

/// R5-M1/REV-1/2 (Windows): writes `bytes` through the overlapped
/// pipe. This thread is the SOLE owner of `handle` for the whole
/// write, so `CloseHandle` (on drop) can never race a kernel
/// `WriteFile` touching `overlapped`/`buf`, and no other thread ever
/// calls `CancelIoEx` on this handle (eliminating the handle-reuse
/// TOCTOU). Cancellation arrives level-triggered on the per-child
/// manual-reset `cancel_event`: `close_stdin`'s `SetEvent` is never
/// missed even if issued before `WriteFile` starts, because a pending
/// write waits on BOTH the I/O event and the cancel event, and the
/// slot/`stdin_closed` checks run before every chunk. When cancel
/// wins, this thread itself cancels its own overlapped I/O and waits
/// (`GetOverlappedResult` with `bWait = TRUE`) for the kernel to
/// finish touching `overlapped` and `buf` before returning.
#[cfg(windows)]
fn write_stdin_windows(child: &LiveChild, handle: &OwnedHandle, bytes: &[u8]) -> io::Result<usize> {
    fn closed_error() -> io::Error {
        io::Error::new(ErrorKind::BrokenPipe, "stdin is closed")
    }
    let raw_handle = handle.as_raw_handle() as win32::HANDLE;
    let cancel_raw: Option<win32::HANDLE> = child
        .cancel_event
        .as_ref()
        .map(|event| event.as_raw_handle() as win32::HANDLE);
    let mut offset = 0usize;
    while offset < bytes.len() {
        if child.stdin_closed.load(Ordering::Acquire) || child.kill_flag.load(Ordering::Acquire) {
            return Err(closed_error());
        }
        if let Some(cancel) = cancel_raw {
            #[allow(unsafe_code)]
            let waited = unsafe { win32::WaitForSingleObject(cancel, 0) };
            if waited == win32::WAIT_OBJECT_0 {
                return Err(closed_error());
            }
        }
        let io_event = create_manual_event()?;
        let io_raw = io_event.as_raw_handle() as win32::HANDLE;
        let mut overlapped = win32::OVERLAPPED::zeroed_with_event(io_raw);
        let remaining = &bytes[offset..];
        let to_write = u32::try_from(remaining.len()).unwrap_or(u32::MAX);
        let mut transferred: win32::DWORD = 0;
        #[allow(unsafe_code)]
        let written = unsafe {
            win32::WriteFile(
                raw_handle,
                remaining.as_ptr().cast::<std::ffi::c_void>(),
                to_write,
                std::ptr::null_mut(),
                &mut overlapped,
            )
        };
        if written == 0 {
            #[allow(unsafe_code)]
            let err_code = unsafe { win32::GetLastError() };
            if err_code != win32::ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err_code as i32));
            }
            // Pending: wait on the I/O event AND the level-triggered
            // cancel event. A cancel issued any time before or during
            // `WriteFile` is observed here — it cannot be missed.
            let wait_result = match cancel_raw {
                Some(cancel) => {
                    let handles = [io_raw, cancel];
                    #[allow(unsafe_code)]
                    unsafe {
                        win32::WaitForMultipleObjects(2, handles.as_ptr(), 0, win32::INFINITE)
                    }
                }
                None => {
                    #[allow(unsafe_code)]
                    unsafe {
                        win32::WaitForSingleObject(io_raw, win32::INFINITE)
                    }
                }
            };
            if cancel_raw.is_some() && wait_result == win32::WAIT_OBJECT_0 + 1 {
                // Cancel won. We exclusively own `handle`, so cancelling
                // our own overlapped I/O cannot race a handle reuse, and
                // the blocking `GetOverlappedResult` guarantees the
                // kernel is done touching `overlapped`/`buf` (and will
                // not signal `io_event`) before they are dropped.
                #[allow(unsafe_code)]
                unsafe {
                    win32::CancelIoEx(raw_handle, &mut overlapped);
                    let mut discarded: win32::DWORD = 0;
                    win32::GetOverlappedResult(raw_handle, &mut overlapped, &mut discarded, 1);
                }
                return Err(closed_error());
            }
            if wait_result != win32::WAIT_OBJECT_0 {
                // Wait failed: capture the error first, then cancel and
                // reap the overlapped I/O before dropping anything.
                #[allow(unsafe_code)]
                let err_code = unsafe { win32::GetLastError() };
                #[allow(unsafe_code)]
                unsafe {
                    win32::CancelIoEx(raw_handle, &mut overlapped);
                    let mut discarded: win32::DWORD = 0;
                    win32::GetOverlappedResult(raw_handle, &mut overlapped, &mut discarded, 1);
                }
                return Err(io::Error::from_raw_os_error(err_code as i32));
            }
            #[allow(unsafe_code)]
            let harvested = unsafe {
                win32::GetOverlappedResult(raw_handle, &mut overlapped, &mut transferred, 0)
            };
            if harvested == 0 {
                return Err(io::Error::last_os_error());
            }
            if transferred == 0 {
                return Err(io::Error::new(ErrorKind::WriteZero, "stdin write zero"));
            }
            offset += transferred as usize;
            continue;
        }
        // Completed synchronously: harvest the byte count.
        #[allow(unsafe_code)]
        let harvested =
            unsafe { win32::GetOverlappedResult(raw_handle, &mut overlapped, &mut transferred, 0) };
        if harvested == 0 {
            return Err(io::Error::last_os_error());
        }
        if transferred == 0 {
            return Err(io::Error::new(ErrorKind::WriteZero, "stdin write zero"));
        }
        offset += transferred as usize;
    }
    Ok(bytes.len())
}

/// R3-H1: writes `bytes` WITHOUT holding the stdin slot mutex across
/// blocking I/O. The handle is taken out for the duration of the
/// write (Unix: 25 ms write timeout, polling `stdin_closed` /
/// `kill_flag` on `WouldBlock`/`TimedOut`; Windows: overlapped pipe
/// writes owned by this thread, cancellable race-free via the
/// per-child manual-reset `cancel_event` — no child kill needed).
pub(crate) fn write_stdin(child: &LiveChild, bytes: &[u8]) -> io::Result<usize> {
    // `mut` is only needed by the Unix/fallback `Write` impls; the
    // Windows writer borrows the handle immutably (it exclusively owns
    // it via the taken-out slot, not via `&mut`).
    #[allow(unused_mut)]
    let mut stdin = {
        let mut slot = child.stdin.lock().unwrap_or_else(|err| err.into_inner());
        if slot.closed {
            return Err(io::Error::new(ErrorKind::BrokenPipe, "stdin is closed"));
        }
        match slot.handle.take() {
            Some(stdin) => stdin,
            None => {
                return Err(io::Error::new(ErrorKind::BrokenPipe, "stdin is closed"));
            }
        }
    };
    #[cfg(unix)]
    let result = {
        let mut offset = 0;
        let mut outcome = Ok(bytes.len());
        while offset < bytes.len() {
            if child.stdin_closed.load(Ordering::Acquire) || child.kill_flag.load(Ordering::Acquire)
            {
                outcome = Err(io::Error::new(ErrorKind::BrokenPipe, "stdin is closed"));
                break;
            }
            match stdin.write(&bytes[offset..]) {
                Ok(0) => {
                    outcome = Err(io::Error::new(ErrorKind::WriteZero, "stdin write zero"));
                    break;
                }
                Ok(n) => offset += n,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    // The 25 ms write timeout already waited; loop back
                    // to re-check `stdin_closed` / `kill_flag`.
                    continue;
                }
                Err(err) => {
                    outcome = Err(err);
                    break;
                }
            }
        }
        outcome
    };
    #[cfg(windows)]
    let result = write_stdin_windows(child, &stdin, bytes);
    #[cfg(not(any(unix, windows)))]
    let result = {
        if child.stdin_closed.load(Ordering::Acquire) || child.kill_flag.load(Ordering::Acquire) {
            Err(io::Error::new(ErrorKind::BrokenPipe, "stdin is closed"))
        } else {
            stdin.write_all(bytes).map(|()| bytes.len())
        }
    };
    // Return the handle under the slot lock: `closed` (set by
    // `close_stdin` under the same lock) decides EOF deterministically
    // — no lost-wakeup race between flag store and lock acquisition.
    {
        let mut slot = child.stdin.lock().unwrap_or_else(|err| err.into_inner());
        if slot.closed || child.stdin_closed.load(Ordering::Acquire) {
            drop(stdin);
        } else {
            slot.handle = Some(stdin);
        }
    }
    result
}

/// R3-H1/R3-M1 + R5-M1/REV-1/2: signals closure under the slot lock
/// (short lock, never held across I/O; never a non-blocking lock
/// attempt), drops the handle if idle, and on Windows `SetEvent`s the
/// per-child manual-reset `cancel_event` so the writer thread itself
/// cancels its overlapped write — WITHOUT killing the child and
/// WITHOUT any other thread touching the pipe handle.
pub(crate) fn close_stdin(child: &LiveChild) {
    child.close_stdin_handles();
}

pub(crate) fn note_op(child: &LiveChild, op_id: u64) {
    child
        .op_ids
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .push(op_id);
}

pub(crate) fn op_ids(child: &LiveChild) -> Vec<u64> {
    child
        .op_ids
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone()
}

/// NCP-11: drops a completed op id so `op_ids` tracks only live ops
/// instead of growing by one entry per chunk read for the child's life.
pub(crate) fn forget_op(child: &LiveChild, op_id: u64) {
    child
        .op_ids
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .retain(|id| *id != op_id);
}

pub(crate) fn set_unref(child: &LiveChild, unref: bool) {
    child.unref.store(unref, Ordering::Release);
}

pub(crate) fn is_unref(child: &LiveChild) -> bool {
    child.unref.load(Ordering::Acquire)
}

fn spawn_reader(
    mut reader: impl Read + Send + 'static,
    pipe: Arc<PipeEnd>,
    child: Arc<LiveChild>,
    max_buffer: usize,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; READ_CHUNK];
        loop {
            if child.kill_flag.load(Ordering::Acquire) {
                pipe.mark_eof();
                return;
            }
            match reader.read(&mut buf) {
                Ok(0) => {
                    pipe.mark_eof();
                    return;
                }
                Ok(n) => {
                    match pipe.push(&buf[..n], max_buffer) {
                        PushOutcome::Delivered => {}
                        PushOutcome::Overflow => {
                            child.overflow.store(true, Ordering::Release);
                            // Kill synchronously NOW: only setting kill_flag
                            // lets the child EPIPE-exit(1) when this reader
                            // drops the pipe end before the waiter's next
                            // 15 ms poll notices the flag.
                            let _ = child.request_kill(Some("SIGKILL"));
                            // R8: close the SIBLING pipe too (request_kill
                            // already does), so its reader never stays
                            // parked backpressured on a dead child.
                            child.close_pipes();
                            pipe.mark_overflow();
                            return;
                        }
                        PushOutcome::Aborted => {
                            // Killed/dropped while backpressured: stop
                            // quietly (no overflow flag).
                            pipe.mark_eof();
                            return;
                        }
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    pipe.mark_eof();
                    return;
                }
            }
        }
    })
}

fn spawn_waiter(child: Arc<LiveChild>, timeout_ms: Option<u64>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        // NCP-15: `timeout: 0` means no timeout, never an expired deadline.
        let deadline = match timeout_ms {
            Some(ms) if ms > 0 => Instant::now().checked_add(Duration::from_millis(ms)),
            _ => None,
        };
        loop {
            if child.exit.is_done() {
                return;
            }
            let now = Instant::now();
            if deadline.is_some_and(|at| now >= at) || child.kill_flag.load(Ordering::Acquire) {
                if deadline.is_some_and(|at| now >= at) {
                    child.killed.store(true, Ordering::Release);
                    child.kill_flag.store(true, Ordering::Release);
                    // R8: timeout teardown wakes backpressured readers now.
                    child.close_pipes();
                }
                child.kill_and_reap();
                return;
            }
            let status = {
                let mut guard = child.child.lock().unwrap_or_else(|err| err.into_inner());
                match guard.as_mut() {
                    Some(proc) => proc.try_wait(),
                    None => return,
                }
            };
            match status {
                Ok(Some(status)) => {
                    let mut guard = child.child.lock().unwrap_or_else(|err| err.into_inner());
                    drop(guard.take());
                    drop(guard);
                    child.exit.record(wait_from_status(
                        status,
                        child.overflow.load(Ordering::Acquire),
                        child.kill_signal_snapshot(),
                    ));
                    return;
                }
                Ok(None) => {
                    let slice = Duration::from_millis(15);
                    let sleep = match deadline {
                        Some(at) => at.saturating_duration_since(Instant::now()).min(slice),
                        None => slice,
                    };
                    if !sleep.is_zero() {
                        std::thread::sleep(sleep);
                    }
                }
                Err(_) => {
                    child.exit.record(wait_io_error());
                    return;
                }
            }
        }
    })
}

fn wait_from_status(
    status: ExitStatus,
    overflow: bool,
    kill_signal: Option<&'static str>,
) -> WaitResult {
    let extracted = extract_signal(&status);
    // Windows: a host kill is `TerminateProcess(handle, 1)`, so the
    // status carries exit code 1 and no OS signal. ONLY then (recorded
    // signal AND code == Some(1)) does Node report `code: null` with
    // the requested signal; a natural exit (0, 42, ...) is never masked.
    #[cfg(windows)]
    if extracted.is_none()
        && status.code() == Some(1)
        && let Some(signal) = kill_signal
    {
        return WaitResult {
            status: None,
            signal: Some(signal.to_owned()),
            error_code: overflow.then_some("ERR_CHILD_PROCESS_STDIO_MAXBUFFER"),
            error_message: overflow.then(|| "child stdio exceeded maxBuffer".to_owned()),
        };
    }
    #[cfg(not(windows))]
    let _ = &kill_signal;
    if overflow {
        WaitResult {
            status: status.code(),
            signal: extracted,
            error_code: Some("ERR_CHILD_PROCESS_STDIO_MAXBUFFER"),
            error_message: Some("child stdio exceeded maxBuffer".to_owned()),
        }
    } else {
        WaitResult {
            status: status.code(),
            signal: extracted,
            error_code: None,
            error_message: None,
        }
    }
}

fn wait_io_error() -> WaitResult {
    WaitResult {
        status: None,
        signal: None,
        error_code: Some("EIO"),
        error_message: Some("failed while waiting for child".to_owned()),
    }
}

fn spawn_core_error(err: NodeCoreError) -> SpawnStartError {
    match err.code() {
        vaeljs_node_core::NodeCoreErrorCode::NotFound => SpawnStartError::Failed {
            code: "ENOENT",
            message: "failed to spawn child process".to_owned(),
        },
        vaeljs_node_core::NodeCoreErrorCode::PermissionDenied => SpawnStartError::Failed {
            code: "EACCES",
            message: "failed to spawn child process".to_owned(),
        },
        _ => SpawnStartError::Validation(err),
    }
}

fn io_code(err: &io::Error) -> &'static str {
    match err.kind() {
        ErrorKind::NotFound => "ENOENT",
        ErrorKind::PermissionDenied => "EACCES",
        _ => "EIO",
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// R3-H1/REV-2: `close_stdin` against a non-reading child must
    /// unblock a writer stuck on a full pipe without deadlocking and
    /// without the writer restoring the handle (deterministic EOF).
    #[test]
    fn close_stdin_unblocks_writer_on_non_reading_child() {
        let mut table = LiteChildTable::default();
        let opts = SpawnOptions {
            stdin_mode: StdioMode::Pipe,
            stdout_mode: StdioMode::Ignore,
            stderr_mode: StdioMode::Ignore,
            ..SpawnOptions::default()
        };
        let started = match table.start("/bin/sleep", &["5".to_owned()], &opts) {
            Ok(started) => started,
            Err(_) => panic!("sleep child spawns"),
        };
        let child = table.get(started.id).expect("live child");

        // 1 MiB far exceeds the pipe buffer; `/bin/sleep` never reads.
        let payload = vec![b'x'; 1024 * 1024];
        let (tx, rx) = mpsc::channel();
        let writer_child = Arc::clone(&child);
        let writer = std::thread::spawn(move || {
            let result = write_stdin(&writer_child, &payload);
            let _ = tx.send(result.map_err(|err| err.kind()));
        });
        // Let the writer fill the pipe and block on its 25 ms timeout.
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            rx.try_recv().is_err(),
            "writer must still be blocked before close_stdin"
        );

        close_stdin(&child);

        let outcome = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("close_stdin must unblock the writer (no deadlock)");
        assert_eq!(outcome, Err(ErrorKind::BrokenPipe));
        writer.join().expect("writer thread joins");

        // The slot stays closed: later writes fail immediately.
        assert_eq!(
            write_stdin(&child, b"late").map_err(|err| err.kind()),
            Err(ErrorKind::BrokenPipe)
        );

        let _ = table.kill(started.id, None);
        table.release(started.id);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// R5-M1/REV-1/2: `close_stdin` against a non-reading child must
    /// unblock an overlapped-pipe writer stuck on a full pipe promptly
    /// (manual-reset `cancel_event` + writer-owned `CancelIoEx`),
    /// without deadlocking and without the writer restoring the
    /// handle (deterministic EOF).
    #[test]
    fn close_stdin_unblocks_writer_on_non_reading_child() {
        let mut table = LiteChildTable::default();
        let opts = SpawnOptions {
            stdin_mode: StdioMode::Pipe,
            stdout_mode: StdioMode::Ignore,
            stderr_mode: StdioMode::Ignore,
            ..SpawnOptions::default()
        };
        // `ping` sleeps without ever reading stdin (Windows analogue
        // of `/bin/sleep` in the Unix test above).
        let args = ["-n".to_owned(), "10".to_owned(), "127.0.0.1".to_owned()];
        let started = match table.start("ping", &args, &opts) {
            Ok(started) => started,
            Err(_) => panic!("ping child spawns"),
        };
        let child = table.get(started.id).expect("live child");

        // 1 MiB far exceeds the 64 KiB pipe buffer; `ping` never reads.
        let payload = vec![b'x'; 1024 * 1024];
        let (tx, rx) = mpsc::channel();
        let writer_child = Arc::clone(&child);
        let writer = std::thread::spawn(move || {
            let result = write_stdin(&writer_child, &payload);
            let _ = tx.send(result.map_err(|err| err.kind()));
        });
        // Let the writer fill the pipe and block in overlapped I/O.
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            rx.try_recv().is_err(),
            "writer must still be blocked before close_stdin"
        );

        close_stdin(&child);

        let outcome = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("close_stdin must unblock the writer (no deadlock)");
        assert_eq!(outcome, Err(ErrorKind::BrokenPipe));
        writer.join().expect("writer thread joins");

        // The slot stays closed: later writes fail immediately.
        assert_eq!(
            write_stdin(&child, b"late").map_err(|err| err.kind()),
            Err(ErrorKind::BrokenPipe)
        );

        let _ = table.kill(started.id, None);
        table.release(started.id);
    }
}

#[cfg(test)]
mod r8_tests {
    use super::*;
    use std::sync::mpsc;

    fn test_pipe() -> (Arc<PipeEnd>, Arc<AtomicUsize>) {
        let shared = Arc::new(AtomicUsize::new(0));
        (Arc::new(PipeEnd::new(Arc::clone(&shared))), shared)
    }

    /// R8: a chunk blocked with NO consumption overflows at the bounded
    /// stall deadline instead of parking the reader thread forever
    /// (which deadlocked `LiteChildTable::drop`'s join).
    #[test]
    fn push_stall_without_consumption_overflows() {
        let (pipe, _shared) = test_pipe();
        assert!(matches!(pipe.push(&[1u8; 8], 8), PushOutcome::Delivered));
        let started = Instant::now();
        let outcome = pipe.push(&[2u8; 8], 8);
        assert!(matches!(outcome, PushOutcome::Overflow));
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(1500) && elapsed < Duration::from_secs(10),
            "stall overflow must land at the ~2s deadline, took {elapsed:?}"
        );
    }

    /// R8: single chunk larger than `maxBuffer` (incl. zero) overflows
    /// immediately, without waiting for the stall deadline.
    #[test]
    fn push_oversized_chunk_overflows_immediately() {
        let (pipe, _shared) = test_pipe();
        let started = Instant::now();
        assert!(matches!(pipe.push(&[1u8; 8], 0), PushOutcome::Overflow));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "oversized chunk must not wait"
        );
    }

    /// R8: `close_pipes()`'s underlying `mark_eof` (the release/kill/
    /// detach wake) aborts a backpressured push thread in 0 ms and
    /// dropping the pipe releases the shared-budget charge.
    #[test]
    fn mark_eof_wakes_backpressured_push_and_releases_budget() {
        let (pipe, shared) = test_pipe();
        assert!(matches!(pipe.push(&[1u8; 8], 8), PushOutcome::Delivered));
        let (tx, rx) = mpsc::channel();
        let blocked = Arc::clone(&pipe);
        let handle = std::thread::spawn(move || {
            let outcome = blocked.push(&[2u8; 8], 8);
            let _ = tx.send(matches!(outcome, PushOutcome::Aborted));
        });
        std::thread::sleep(Duration::from_millis(50));
        pipe.mark_eof();
        assert!(
            rx.recv_timeout(Duration::from_secs(2))
                .expect("push must wake on close"),
            "backpressured push must abort quietly on close"
        );
        handle.join().expect("reader thread joins");
        drop(pipe);
        assert_eq!(
            shared.load(Ordering::Acquire),
            0,
            "queued chunk reservations must release the shared budget"
        );
    }

    /// R9: a REAL blocked push on a full pipe, with a fast 360 ms stall
    /// limit, succeeds only because each partial pop (16 B every 140 ms)
    /// resets the deadline: the 48 B producer chunk needs 3 pops to fit
    /// in the 64 B pipe, so it stays blocked ~420 ms in total — past a
    /// single 360 ms window. Without deadline-reset on partial
    /// progress it would overflow; with it, every byte delivers cleanly.
    /// The opposite case (no pops for >120 ms) deterministically
    /// overflows.
    #[test]
    fn push_with_active_consumption_delivers() {
        fn pop_chunk(pipe: &PipeEnd) -> Vec<u8> {
            match pipe.arm(false, Box::new(|_| {})) {
                ArmRead::Ready(chunk) => {
                    let bytes = chunk.bytes.expect("queued chunk must have bytes");
                    assert_eq!(bytes.len(), chunk.reservation.bytes(), "sanity");
                    bytes
                }
                ArmRead::Armed => panic!("queued chunk must be ready"),
            }
        }
        let (pipe, _shared) = test_pipe();
        // Fill the pipe to max_buffer: 4 x 16 B = 64 B.
        for value in [1u8, 2, 3, 4] {
            assert!(matches!(
                pipe.push(&[value; 16], 64),
                PushOutcome::Delivered
            ));
        }
        let stall_limit = Duration::from_millis(360);
        let producer_pipe = Arc::clone(&pipe);
        let producer = std::thread::spawn(move || {
            producer_pipe.push_with_stall_limit(&[9u8; 48], 64, stall_limit)
        });
        // R10: synchronize EACH partial pop with the producer
        // re-entering its blocked wait before the next pop. Blocked #1
        // at total=64; after pop #1 (48) the producer wakes, resets its
        // stall deadline, sees 48+48>64 and re-enters blocked #2;
        // likewise #3 at 32; after pop #3 (16) the 48 B chunk fits.
        fn wait_blocked(pipe: &PipeEnd, expected: usize) {
            let wait_started = Instant::now();
            while pipe.blocked_count() < expected {
                assert!(
                    wait_started.elapsed() < Duration::from_secs(5),
                    "producer must re-enter blocked wait #{expected}"
                );
                std::thread::yield_now();
            }
        }
        // R9 entry signal, then R10 blocked_count confirmation for #1.
        let wait_started = Instant::now();
        while !pipe.is_waiting_for_space() {
            assert!(
                wait_started.elapsed() < Duration::from_secs(5),
                "producer must enter its blocked wait"
            );
            std::thread::yield_now();
        }
        wait_blocked(&pipe, 1);
        let started = Instant::now();
        // Consumer (this thread): pop 16 B every 140 ms while the
        // producer is blocked, freeing exactly enough space after the
        // third pop for the 48 B chunk to fit.
        let mut delivered = Vec::new();
        std::thread::sleep(Duration::from_millis(140));
        let chunk = pop_chunk(&pipe);
        assert_eq!(chunk.len(), 16);
        delivered.extend_from_slice(&chunk);
        wait_blocked(&pipe, 2);
        std::thread::sleep(Duration::from_millis(140));
        let chunk = pop_chunk(&pipe);
        assert_eq!(chunk.len(), 16);
        delivered.extend_from_slice(&chunk);
        wait_blocked(&pipe, 3);
        std::thread::sleep(Duration::from_millis(140));
        let chunk = pop_chunk(&pipe);
        assert_eq!(chunk.len(), 16);
        delivered.extend_from_slice(&chunk);
        let outcome = producer.join().expect("producer thread joins");
        assert!(
            matches!(outcome, PushOutcome::Delivered),
            "partial pops every 140ms must reset the 360ms stall deadline"
        );
        assert!(
            pipe.blocked_count() >= 3,
            "producer must actually have blocked, blocked_count={}",
            pipe.blocked_count()
        );
        assert!(
            started.elapsed() > stall_limit,
            "producer must have stayed blocked past one stall window, took {:?}",
            started.elapsed()
        );
        // Remaining queued chunks: the un-popped 4th fill chunk, then
        // the producer chunk delivered cleanly behind it.
        let chunk = pop_chunk(&pipe);
        assert_eq!(chunk, vec![4u8; 16]);
        delivered.extend_from_slice(&chunk);
        let chunk = pop_chunk(&pipe);
        assert_eq!(chunk, vec![9u8; 48]);
        delivered.extend_from_slice(&chunk);
        let mut expected = Vec::new();
        for value in [1u8, 2, 3, 4, 9] {
            let repeat = if value == 9 { 48 } else { 16 };
            expected.extend_from_slice(&[value; 48][..repeat]);
        }
        assert_eq!(delivered, expected, "every byte must deliver cleanly");

        // No consumption for >120 ms: the blocked push overflows.
        let (pipe, _shared) = test_pipe();
        for _ in 0..4 {
            assert!(matches!(pipe.push(&[1u8; 16], 64), PushOutcome::Delivered));
        }
        let started = Instant::now();
        let outcome = pipe.push_with_stall_limit(&[9u8; 48], 64, Duration::from_millis(120));
        assert!(matches!(outcome, PushOutcome::Overflow));
        assert!(
            started.elapsed() >= Duration::from_millis(120),
            "overflow must land at/after the 120ms stall limit, took {:?}",
            started.elapsed()
        );
    }
}
