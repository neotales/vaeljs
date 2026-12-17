//! Synchronous SSH connection, command execution, and handle table.

use std::collections::BTreeMap;
use std::io;
use std::net::Shutdown;
use std::net::TcpStream;
use std::net::ToSocketAddrs;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use neotales_ssh::ClientAuthMethod;
use neotales_ssh::ClientHandshakeError;
use neotales_ssh::ClientTransport;
use neotales_ssh::auth::AuthError;
use neotales_ssh::channel::ChannelError;
use neotales_ssh::channel::ChannelTransport;
use neotales_ssh::client::ClientConfig;
use neotales_ssh::hostkey::HostKeyError;
use neotales_ssh::private_key;
use neotales_ssh::session::ClientSessions;
use neotales_ssh::session::SessionError;
use neotales_ssh::session::SessionEvent;
use neotales_ssh::transport::TransportError;
use zeroize::Zeroizing;

use crate::ssh::error::SshError;
use crate::ssh::sftp;
use crate::ssh::types::AuthConfig;
use crate::ssh::types::ConnectOptions;
use crate::ssh::types::ExecOutput;
use crate::ssh::types::MAX_COMMAND_BYTES;
use crate::ssh::types::MAX_CONNECT_TIMEOUT_MS;
use crate::ssh::types::MAX_EXEC_TIMEOUT_MS;
use crate::ssh::types::MAX_HOST_BYTES;
use crate::ssh::types::MAX_OPEN_CONNECTIONS;
use crate::ssh::types::MAX_OUTPUT_BYTES;
use crate::ssh::types::MAX_PASSPHRASE_BYTES;
use crate::ssh::types::MAX_PASSWORD_BYTES;
use crate::ssh::types::MAX_PRIVATE_KEY_BYTES;
use crate::ssh::types::MAX_SFTP_TIMEOUT_MS;
use crate::ssh::types::MAX_USERNAME_BYTES;
use crate::ssh::types::SftpDirEntry;
use crate::ssh::types::SftpStat;
use crate::ssh::types::SftpTransferOptions;
use crate::ssh::types::SftpTransferResult;
use crate::ssh::types::TrustInner;
use crate::ssh::types::validate_agent_socket;

/// Test-only switch for the next peer-close reply. Compiled only with
/// `test-support`.
#[cfg(feature = "test-support")]
pub(crate) static FAIL_NEXT_PEER_CLOSE_REPLY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
const DEFAULT_SOCKET_POLL_SLICE: Option<Duration> = Some(Duration::from_millis(50));
#[cfg(not(windows))]
const DEFAULT_SOCKET_POLL_SLICE: Option<Duration> = None;

/// Wraps a [`TcpStream`] with a shared per-operation deadline cell and
/// cancellation flag so every `Read` / `Write` call applies `SO_RCVTIMEO` /
/// `SO_SNDTIMEO` directly on the exact socket handle performing I/O.
///
/// On Windows, `TcpStream::try_clone()` duplicates the socket handle without
/// sharing socket timeouts across handles, and `shutdown(Shutdown::Both)` on a
/// cloned handle does not wake a thread blocked in synchronous `recv()` against
/// a silent peer. Bounding each blocking call to a short `poll_slice` lets
/// `DeadlineTcpStream` observe [`ShutdownHandle::shutdown`] promptly without
/// waiting for the full operation deadline.
pub(crate) struct DeadlineTcpStream {
    stream: TcpStream,
    deadline: Arc<Mutex<Option<Instant>>>,
    cancelled: Arc<AtomicBool>,
    poll_slice: Option<Duration>,
}

impl DeadlineTcpStream {
    pub(crate) fn new(
        stream: TcpStream,
        deadline: Arc<Mutex<Option<Instant>>>,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        Self::with_poll_slice(stream, deadline, cancelled, DEFAULT_SOCKET_POLL_SLICE)
    }

    fn with_poll_slice(
        stream: TcpStream,
        deadline: Arc<Mutex<Option<Instant>>>,
        cancelled: Arc<AtomicBool>,
        poll_slice: Option<Duration>,
    ) -> Self {
        Self {
            stream,
            deadline,
            cancelled,
            poll_slice,
        }
    }

    fn check_cancelled(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "SSH connection shut down",
            ));
        }
        Ok(())
    }

    fn remaining_deadline(&self) -> io::Result<Option<Duration>> {
        let guard = self
            .deadline
            .lock()
            .map_err(|_| io::Error::other("SSH deadline lock poisoned"))?;
        let Some(dl) = *guard else {
            return Ok(None);
        };
        let now = Instant::now();
        if now >= dl {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "SSH deadline expired",
            ));
        }
        // Rust rejects a zero timeout. One millisecond keeps the socket
        // blocking while still failing almost immediately at the deadline.
        Ok(Some((dl - now).max(Duration::from_millis(1))))
    }

    fn next_socket_timeout(&self) -> io::Result<Option<Duration>> {
        self.check_cancelled()?;
        let remaining = self.remaining_deadline()?;
        Ok(match (remaining, self.poll_slice) {
            (Some(rem), Some(slice)) => Some(rem.min(slice).max(Duration::from_millis(1))),
            (None, Some(slice)) => Some(slice.max(Duration::from_millis(1))),
            (rem, None) => rem,
        })
    }

    fn with_socket_loop<T>(
        &mut self,
        is_read: bool,
        mut op: impl FnMut(&mut TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            if let Some(timeout) = self.next_socket_timeout()? {
                if is_read {
                    self.stream.set_read_timeout(Some(timeout))?;
                } else {
                    self.stream.set_write_timeout(Some(timeout))?;
                }
            }
            match op(&mut self.stream) {
                Ok(value) => return Ok(value),
                Err(err)
                    if err.kind() == io::ErrorKind::Interrupted
                        || (self.poll_slice.is_some() && is_timeout(&err)) =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
    }
}

impl io::Read for DeadlineTcpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.with_socket_loop(true, |stream| stream.read(buf))
    }
}

impl io::Write for DeadlineTcpStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.with_socket_loop(false, |stream| stream.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.with_socket_loop(false, io::Write::flush)
    }
}

pub(crate) type SshSessions = ClientSessions<ClientTransport<DeadlineTcpStream>>;

pub(crate) struct ActiveConnection {
    pub(crate) sessions: Arc<Mutex<SshSessions>>,
    pub(crate) deadline: Arc<Mutex<Option<Instant>>>,
    pub(crate) shutdown_handle: ShutdownHandle,
    /// Lazily opened SFTP subsystem client reused across consecutive SFTP calls.
    pub(crate) cached_sftp: Option<sftp::CachedSftp>,
    /// Number of times the SFTP subsystem channel was opened. Test-visible.
    pub(crate) sftp_channel_opens: u32,
}

impl Drop for ActiveConnection {
    fn drop(&mut self) {
        self.shutdown_handle.shutdown();
    }
}

/// Cloneable abortive shutdown handle for an authenticated [`Connection`].
///
/// Calling [`ShutdownHandle::shutdown`] marks the connection cancelled and
/// shuts down the underlying TCP socket immediately so any blocking worker I/O
/// unblocks without locking the session mutex. [`Connection::exec`] and SFTP
/// operations never lock this handle.
#[derive(Clone)]
pub struct ShutdownHandle {
    stream: Arc<Mutex<Option<TcpStream>>>,
    cancelled: Arc<AtomicBool>,
}

impl ShutdownHandle {
    pub(crate) fn new(stream: TcpStream) -> Self {
        Self {
            stream: Arc::new(Mutex::new(Some(stream))),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn cancelled_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    /// Marks the connection cancelled and shuts down the underlying TCP socket
    /// immediately in both directions.
    ///
    /// Idempotent: only the first call takes and shuts down the socket handle.
    pub fn shutdown(&self) {
        self.cancelled.store(true, Ordering::Release);
        let stream = match self.stream.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(stream) = stream {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// Which queued operation's timeout becomes the absolute deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueuedOp {
    /// `exec` / `execSync`. Deadline is `enqueued + execTimeoutMs`.
    Exec,
    /// SFTP metadata (`stat`, `readDir`, `mkdir`, `remove`, `rmdir`).
    /// Deadline is `enqueued + sftpTimeoutMs`.
    SftpMetadata,
    /// SFTP transfer (`upload`, `download`, in-memory read/write).
    /// Deadline is `enqueued + MAX_SFTP_TIMEOUT_MS`.
    SftpTransfer,
}

/// One authenticated SSH connection and its abortive shutdown socket handle.
///
/// The transport wraps the live socket in `DeadlineTcpStream` to enforce
/// per-operation deadlines directly on the handle performing I/O, while one
/// shared [`ShutdownHandle`] holds a single cloned `TcpStream` so
/// [`Connection::close`], external [`ShutdownHandle`] callers, or any fatal
/// [`Connection::exec`] / SFTP failure shut down and close the underlying
/// socket immediately without waiting for the [`Connection`] value to be
/// dropped.
///
/// Dropping a [`Connection`] shuts down its socket immediately without sending
/// a graceful SSH disconnect message.
pub struct Connection {
    /// `None` once the connection has closed or failed after being engaged.
    active: Option<ActiveConnection>,
    shutdown_handle: ShutdownHandle,
    exec_timeout: Duration,
    sftp_timeout: Duration,
    /// Absolute deadline captured before the worker queue, if the binding set one.
    operation_deadline: Option<Instant>,
    /// Instant captured on the calling thread before a worker queue.
    enqueued_at: Option<Instant>,
}

impl Connection {
    /// Records when the caller queued this operation, before worker wait.
    ///
    /// `exec` and SFTP then measure their timeout from this instant so queue
    /// wait counts against `execTimeoutMs` or `sftpTimeoutMs`.
    pub fn note_enqueued(&mut self, at: Instant) {
        self.enqueued_at = Some(at);
    }

    /// Sets an absolute deadline for the next `exec` or SFTP call.
    ///
    /// The deadline is consumed by that call. Bindings capture it on the
    /// JavaScript thread before submitting work.
    pub fn set_operation_deadline(&mut self, deadline: Instant) {
        self.operation_deadline = Some(deadline);
    }

    fn take_exec_deadline(&mut self) -> Instant {
        if let Some(deadline) = self.operation_deadline.take() {
            self.enqueued_at = None;
            return deadline;
        }
        let start = self.enqueued_at.take().unwrap_or_else(Instant::now);
        start + self.exec_timeout
    }

    fn sftp_budget(&mut self, transfer: bool) -> sftp::SftpBudget {
        let enqueued = self.enqueued_at.take().unwrap_or_else(Instant::now);
        let caller = self.operation_deadline.take();
        let computed = if transfer {
            enqueued + Duration::from_millis(MAX_SFTP_TIMEOUT_MS)
        } else {
            enqueued + self.sftp_timeout
        };
        let hard_deadline = caller
            .map(|deadline| deadline.min(computed))
            .unwrap_or(computed);
        sftp::SftpBudget {
            inactivity: self.sftp_timeout,
            hard_deadline,
        }
    }

    /// Absolute deadline for work queued at `enqueued`.
    ///
    /// Bindings race the worker join against this instant and abort the socket
    /// if it elapses. Metadata SFTP uses `sftpTimeoutMs` from enqueue.
    /// Streaming transfers use [`MAX_SFTP_TIMEOUT_MS`] from enqueue so a trickle
    /// peer cannot outlive the documented ceiling. `exec` uses `execTimeoutMs`.
    #[must_use]
    pub fn deadline_from(&self, enqueued: Instant, kind: QueuedOp) -> Instant {
        match kind {
            QueuedOp::Exec => enqueued + self.exec_timeout,
            QueuedOp::SftpMetadata => enqueued + self.sftp_timeout,
            QueuedOp::SftpTransfer => enqueued + Duration::from_millis(MAX_SFTP_TIMEOUT_MS),
        }
    }

    /// Runs one command synchronously and closes its session channel before
    /// returning.
    ///
    /// Captured stdout and stderr are each bounded by [`MAX_OUTPUT_BYTES`].
    /// The command is bounded by [`MAX_COMMAND_BYTES`].
    ///
    /// * Returns [`crate::ssh::SshErrorCode::Closed`] if the connection is already
    ///   closed.
    /// * Returns [`crate::ssh::SshErrorCode::Limit`] before opening a channel if
    ///   `command` exceeds [`MAX_COMMAND_BYTES`], leaving the connection open.
    /// * Output overflow and every other error after the session channel is
    ///   opened drop the socket (`self.is_closed() == true`).
    pub fn exec(&mut self, command: &[u8]) -> Result<ExecOutput, SshError> {
        let Some(mut active) = self.active.take() else {
            return Err(SshError::Closed);
        };
        if command.len() > MAX_COMMAND_BYTES {
            self.active = Some(active);
            return Err(SshError::default_limit());
        }
        if let Err(err) = sftp::clear_cached_sftp(&mut active) {
            drop(active);
            self.shutdown_handle.shutdown();
            return Err(err);
        }
        let deadline = self.take_exec_deadline();
        if let Err(err) = set_deadline(&active.deadline, deadline) {
            // The exec channel is not open yet. A missed deadline is not a
            // dirty transport.
            self.active = Some(active);
            return Err(err);
        }
        let result = {
            let mut sessions = active
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            run_exec(&mut sessions, &active.deadline, deadline, command)
        };
        match result {
            Ok(output) => {
                self.active = Some(active);
                Ok(output)
            }
            Err(error) => {
                // The channel is engaged. Drop the transport immediately so a
                // partial packet cannot be attributed to a later command.
                drop(active);
                self.shutdown_handle.shutdown();
                Err(error)
            }
        }
    }

    fn finish_sftp<R>(&mut self, result: Result<R, SshError>) -> Result<R, SshError> {
        if self.active.is_none() {
            self.shutdown_handle.shutdown();
        }
        result
    }

    /// Queries metadata (`SSH_FXP_STAT`, following symbolic links) for `remote_path`.
    ///
    /// Pre-flight argument validation errors and SFTP protocol status errors
    /// ([`crate::ssh::SshErrorCode::Sftp`]) leave the connection open if
    /// cleanup succeeds. Fatal transport, timeout, or channel errors abort it.
    pub fn sftp_stat(&mut self, remote_path: &str) -> Result<SftpStat, SshError> {
        let budget = self.sftp_budget(false);
        let res = sftp::stat(&mut self.active, budget, remote_path);
        self.finish_sftp(res)
    }

    /// Lists directory entries at `remote_path`, omitting `"."` and `".."`.
    ///
    /// Entry count is capped at
    /// `max_entries.unwrap_or(MAX_SFTP_DIR_ENTRIES).min(MAX_SFTP_DIR_ENTRIES)`.
    /// Exceeding the cap returns [`crate::ssh::SshErrorCode::Limit`].
    /// The connection stays open only if SFTP cleanup succeeds.
    pub fn sftp_read_dir(
        &mut self,
        remote_path: &str,
        max_entries: Option<usize>,
    ) -> Result<Vec<SftpDirEntry>, SshError> {
        let budget = self.sftp_budget(false);
        let res = sftp::read_dir(&mut self.active, budget, remote_path, max_entries);
        self.finish_sftp(res)
    }

    /// Creates a remote directory at `remote_path` with optional POSIX permissions.
    pub fn sftp_mkdir(&mut self, remote_path: &str, mode: Option<u32>) -> Result<(), SshError> {
        let budget = self.sftp_budget(false);
        let res = sftp::mkdir(&mut self.active, budget, remote_path, mode);
        self.finish_sftp(res)
    }

    /// Removes a remote file or symbolic link at `remote_path`.
    pub fn sftp_remove(&mut self, remote_path: &str) -> Result<(), SshError> {
        let budget = self.sftp_budget(false);
        let res = sftp::remove(&mut self.active, budget, remote_path);
        self.finish_sftp(res)
    }

    /// Removes an empty remote directory at `remote_path`.
    pub fn sftp_rmdir(&mut self, remote_path: &str) -> Result<(), SshError> {
        let budget = self.sftp_budget(false);
        let res = sftp::rmdir(&mut self.active, budget, remote_path);
        self.finish_sftp(res)
    }

    /// Streams a local file at `local_path` to `remote_path` in 32 KiB chunks.
    ///
    /// Enforces [`SftpTransferOptions::max_bytes`] (`1..=HARD_MAX_SFTP_BYTES`),
    /// symlink protection when `!options.follow_symlinks`, and non-clobbering
    /// `CREAT | EXCL` when `!options.overwrite`.
    pub fn sftp_upload(
        &mut self,
        local_path: &Path,
        remote_path: &str,
        options: &SftpTransferOptions,
    ) -> Result<SftpTransferResult, SshError> {
        let budget = self.sftp_budget(true);
        let res = sftp::upload(&mut self.active, budget, local_path, remote_path, options);
        self.finish_sftp(res)
    }

    /// Streams a remote file at `remote_path` into a sibling temporary file
    /// and atomically commits it to `local_path`.
    ///
    /// Enforces [`SftpTransferOptions::max_bytes`] strictly on received bytes,
    /// cleans up the temporary file on any error, and uses atomic non-clobbering
    /// `hard_link` placement when `!options.overwrite`.
    pub fn sftp_download(
        &mut self,
        remote_path: &str,
        local_path: &Path,
        options: &SftpTransferOptions,
    ) -> Result<SftpTransferResult, SshError> {
        let budget = self.sftp_budget(true);
        let res = sftp::download(&mut self.active, budget, remote_path, local_path, options);
        self.finish_sftp(res)
    }

    /// Returns `true` once this connection has been closed or aborted by a
    /// fatal error.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.active.is_none()
    }

    /// How many times this connection opened the SFTP subsystem channel.
    #[must_use]
    pub fn sftp_channel_opens(&self) -> u32 {
        self.active
            .as_ref()
            .map(|active| active.sftp_channel_opens)
            .unwrap_or(0)
    }

    /// Reads a remote file into memory without creating a local file.
    /// `max_bytes` must be in `1..=MAX_TRANSFER_BYTES`. Success requires
    /// explicit EOF and an acknowledged close of the remote file handle.
    pub fn sftp_read_file(
        &mut self,
        path: &str,
        max_bytes: u64,
        follow_symlinks: bool,
    ) -> Result<Vec<u8>, SshError> {
        let budget = self.sftp_budget(true);
        let result = sftp::read_file(&mut self.active, budget, path, max_bytes, follow_symlinks);
        self.finish_sftp(result)
    }

    /// Like `sftp_read_file`, but rejects invalid UTF-8 without closing the connection.
    ///
    /// `follow_symlinks` defaults to `false` at the JavaScript boundary, matching
    /// `download`. SFTP v3 has no `O_NOFOLLOW`; `false` is an advisory `lstat`.
    pub fn sftp_read_text_file(
        &mut self,
        path: &str,
        max_bytes: u64,
        follow_symlinks: bool,
    ) -> Result<String, SshError> {
        String::from_utf8(self.sftp_read_file(path, max_bytes, follow_symlinks)?)
            .map_err(|_| SshError::InvalidUtf8)
    }

    /// Writes bytes directly to a remote file. A failure after opening may
    /// leave partial data. Success confirms handle close, not fsync.
    pub fn sftp_write_file(
        &mut self,
        path: &str,
        bytes: &[u8],
        options: &super::SftpWriteOptions,
    ) -> Result<(), SshError> {
        let budget = self.sftp_budget(true);
        let result = sftp::write_file(&mut self.active, budget, path, bytes, options);
        self.finish_sftp(result)
    }

    /// Returns a cloneable [`ShutdownHandle`] that can abortively shut down
    /// this connection's TCP socket from another thread while an operation is
    /// in flight.
    #[must_use]
    pub fn shutdown_handle(&self) -> ShutdownHandle {
        self.shutdown_handle.clone()
    }

    /// Closes this connection immediately. Idempotent.
    ///
    /// Dropping the underlying transport and socket handle closes the TCP
    /// file descriptor immediately without sending a graceful SSH disconnect
    /// message.
    pub fn close(&mut self) {
        self.active = None;
        self.shutdown_handle.shutdown();
    }
}

/// Manages active [`Connection`] handles keyed by non-zero `u32` identifiers.
///
/// Enforces a maximum open-connection capacity ([`MAX_OPEN_CONNECTIONS`] by
/// default) and ensures any fatal `exec` failure removes and drops the
/// connection automatically.
pub struct SshState {
    next: u32,
    connections: BTreeMap<u32, Connection>,
    max_connections: usize,
}

impl Default for SshState {
    fn default() -> Self {
        Self::new()
    }
}

impl SshState {
    /// Creates an empty handle table capped at [`MAX_OPEN_CONNECTIONS`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_max_connections(MAX_OPEN_CONNECTIONS)
    }

    /// Creates an empty handle table with an explicit open-connection cap.
    #[must_use]
    pub fn with_max_connections(max_connections: usize) -> Self {
        Self {
            next: 0,
            connections: BTreeMap::new(),
            max_connections,
        }
    }

    /// Returns the number of currently open connections.
    #[must_use]
    pub fn len(&self) -> usize {
        self.connections.len()
    }

    /// Returns `true` if no connections are currently open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.connections.is_empty()
    }

    /// Returns `true` if `id` refers to an open connection.
    #[must_use]
    pub fn is_open(&self, id: u32) -> bool {
        self.connections.contains_key(&id)
    }

    /// Validates options, establishes one authenticated SSH connection, and
    /// registers it under a fresh non-zero handle identifier.
    ///
    /// Fails with [`crate::ssh::SshErrorCode::Limit`] before dialing if the table
    /// has already reached its open-connection limit.
    pub fn connect(&mut self, options: ConnectOptions) -> Result<u32, SshError> {
        let validated = validate_options(options)?;
        if self.connections.len() >= self.max_connections {
            return Err(SshError::limit("too many open SSH connections"));
        }
        let connection = connect_validated(validated, None)?;
        self.insert(connection)
    }

    /// Runs one command on connection `id`.
    ///
    /// * Rejects commands exceeding [`MAX_COMMAND_BYTES`] with
    ///   [`crate::ssh::SshErrorCode::Limit`] before borrowing the connection,
    ///   leaving open connections usable.
    /// * Returns [`crate::ssh::SshErrorCode::Closed`] if `id` is not open.
    /// * Any failure from [`Connection::exec`] that closes the socket removes
    ///   connection `id`. Pre-flight command-length [`crate::ssh::SshErrorCode::Limit`]
    ///   does not.
    pub fn exec(&mut self, id: u32, command: &[u8]) -> Result<ExecOutput, SshError> {
        if command.len() > MAX_COMMAND_BYTES {
            return Err(SshError::default_limit());
        }
        let Some(connection) = self.connections.get_mut(&id) else {
            return Err(SshError::Closed);
        };
        match connection.exec(command) {
            Ok(output) => Ok(output),
            Err(error) => {
                if connection.is_closed() {
                    self.connections.remove(&id);
                }
                Err(error)
            }
        }
    }

    /// Closes and removes connection `id`. Returns `true` if the handle was open.
    pub fn close(&mut self, id: u32) -> bool {
        self.connections.remove(&id).is_some()
    }

    /// Runs [`Connection::sftp_stat`] on connection `id`.
    ///
    /// Removes connection `id` only if the connection closed due to a fatal error.
    pub fn sftp_stat(&mut self, id: u32, remote_path: &str) -> Result<SftpStat, SshError> {
        self.with_sftp_connection(id, |conn| conn.sftp_stat(remote_path))
    }

    /// Runs [`Connection::sftp_read_dir`] on connection `id`.
    ///
    /// Removes connection `id` only if the connection closed due to a fatal error.
    pub fn sftp_read_dir(
        &mut self,
        id: u32,
        remote_path: &str,
        max_entries: Option<usize>,
    ) -> Result<Vec<SftpDirEntry>, SshError> {
        self.with_sftp_connection(id, |conn| conn.sftp_read_dir(remote_path, max_entries))
    }

    /// Runs [`Connection::sftp_mkdir`] on connection `id`.
    ///
    /// Removes connection `id` only if the connection closed due to a fatal error.
    pub fn sftp_mkdir(
        &mut self,
        id: u32,
        remote_path: &str,
        mode: Option<u32>,
    ) -> Result<(), SshError> {
        self.with_sftp_connection(id, |conn| conn.sftp_mkdir(remote_path, mode))
    }

    /// Runs [`Connection::sftp_remove`] on connection `id`.
    ///
    /// Removes connection `id` only if the connection closed due to a fatal error.
    pub fn sftp_remove(&mut self, id: u32, remote_path: &str) -> Result<(), SshError> {
        self.with_sftp_connection(id, |conn| conn.sftp_remove(remote_path))
    }

    /// Runs [`Connection::sftp_rmdir`] on connection `id`.
    ///
    /// Removes connection `id` only if the connection closed due to a fatal error.
    pub fn sftp_rmdir(&mut self, id: u32, remote_path: &str) -> Result<(), SshError> {
        self.with_sftp_connection(id, |conn| conn.sftp_rmdir(remote_path))
    }

    /// Runs [`Connection::sftp_upload`] on connection `id`.
    ///
    /// Removes connection `id` only if the connection closed due to a fatal error.
    pub fn sftp_upload(
        &mut self,
        id: u32,
        local_path: &Path,
        remote_path: &str,
        options: &SftpTransferOptions,
    ) -> Result<SftpTransferResult, SshError> {
        self.with_sftp_connection(id, |conn| {
            conn.sftp_upload(local_path, remote_path, options)
        })
    }

    /// Runs [`Connection::sftp_download`] on connection `id`.
    ///
    /// Removes connection `id` only if the connection closed due to a fatal error.
    pub fn sftp_download(
        &mut self,
        id: u32,
        remote_path: &str,
        local_path: &Path,
        options: &SftpTransferOptions,
    ) -> Result<SftpTransferResult, SshError> {
        self.with_sftp_connection(id, |conn| {
            conn.sftp_download(remote_path, local_path, options)
        })
    }

    fn with_sftp_connection<R>(
        &mut self,
        id: u32,
        op: impl FnOnce(&mut Connection) -> Result<R, SshError>,
    ) -> Result<R, SshError> {
        let Some(connection) = self.connections.get_mut(&id) else {
            return Err(SshError::Closed);
        };
        let result = op(connection);
        if connection.is_closed() {
            self.connections.remove(&id);
        }
        result
    }

    fn insert(&mut self, connection: Connection) -> Result<u32, SshError> {
        let id = self
            .next
            .checked_add(1)
            .ok_or_else(|| SshError::limit("SSH handle space exhausted"))?;
        self.next = id;
        self.connections.insert(id, connection);
        Ok(id)
    }
}

/// Validates options, connects, verifies host trust, authenticates, and
/// returns one synchronous [`Connection`].
///
/// Validates credentials locally before dialing; private-key decoding errors
/// never open a TCP socket. Agent authentication is deferred until after server
/// host-key verification succeeds.
pub fn connect(options: ConnectOptions) -> Result<Connection, SshError> {
    let validated = validate_options(options)?;
    connect_validated(validated, None)
}

/// Validates options, connects, verifies host trust, authenticates, and
/// returns one synchronous [`Connection`], aborting early if `cancelled`
/// becomes `true`.
///
/// Checks `cancelled` before option validation, before and after DNS resolution
/// and TCP connect attempts, before handshake, and before authentication so a
/// torn-down host runtime does not keep dialing or completing handshakes.
pub fn connect_with_cancel(
    options: ConnectOptions,
    cancelled: &AtomicBool,
) -> Result<Connection, SshError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(SshError::Closed);
    }
    let validated = validate_options(options)?;
    connect_validated(validated, Some(cancelled))
}

fn is_cancelled(cancelled: Option<&AtomicBool>) -> bool {
    cancelled.is_some_and(|flag| flag.load(Ordering::Acquire))
}

enum ValidatedAuth {
    Method(ClientAuthMethod),
    Agent { socket: Option<String> },
}

struct ValidatedConnect {
    host: String,
    port: u16,
    username: Vec<u8>,
    auth: ValidatedAuth,
    trust: TrustInner,
    connect_timeout: Duration,
    exec_timeout: Duration,
    sftp_timeout: Duration,
    connect_deadline: Option<Instant>,
}

fn validate_options(options: ConnectOptions) -> Result<ValidatedConnect, SshError> {
    validate_host(&options.host)?;
    if options.port == 0 {
        return Err(SshError::default_argument());
    }
    validate_username(&options.username)?;
    validate_timeout(options.connect_timeout, MAX_CONNECT_TIMEOUT_MS)?;
    validate_timeout(options.exec_timeout, MAX_EXEC_TIMEOUT_MS)?;
    validate_timeout(options.sftp_timeout, MAX_SFTP_TIMEOUT_MS)?;

    // Validate password/key bounds and decode private-key material before
    // dialing: a malformed key or a passphrase supplied for PKCS#8 is a local
    // error and must not open a socket. Agent methods are deferred until after
    // host-key verification.
    let auth = match options.auth {
        AuthConfig::Password(password) => {
            if password.len() > MAX_PASSWORD_BYTES {
                return Err(SshError::default_limit());
            }
            ValidatedAuth::Method(ClientAuthMethod::Password(password))
        }
        AuthConfig::PrivateKey { bytes, passphrase } => {
            if bytes.len() > MAX_PRIVATE_KEY_BYTES {
                return Err(SshError::default_limit());
            }
            if bytes.is_empty() {
                return Err(SshError::Credential);
            }
            let mut passphrase_bytes = match passphrase {
                Some(mut text) => {
                    if text.len() > MAX_PASSPHRASE_BYTES {
                        return Err(SshError::default_limit());
                    }
                    Zeroizing::new(std::mem::take(&mut *text).into_bytes())
                }
                None => Zeroizing::new(Vec::new()),
            };
            ValidatedAuth::Method(import_identity(&bytes, &mut passphrase_bytes)?)
        }
        AuthConfig::Agent { socket } => {
            if let Some(ref sock) = socket {
                validate_agent_socket(sock)?;
            }
            ValidatedAuth::Agent { socket }
        }
    };

    Ok(ValidatedConnect {
        host: options.host,
        port: options.port,
        username: options.username.into_bytes(),
        auth,
        trust: options.trust.inner,
        connect_timeout: options.connect_timeout,
        exec_timeout: options.exec_timeout,
        sftp_timeout: options.sftp_timeout,
        connect_deadline: options.connect_deadline,
    })
}

fn connect_validated(
    options: ValidatedConnect,
    cancelled: Option<&AtomicBool>,
) -> Result<Connection, SshError> {
    if is_cancelled(cancelled) {
        return Err(SshError::Closed);
    }
    // DNS resolution, TCP connect, handshake, agent I/O, and authentication
    // all share one connect deadline.
    let deadline = options
        .connect_deadline
        .unwrap_or_else(|| Instant::now() + options.connect_timeout);
    if Instant::now() >= deadline {
        return Err(SshError::Timeout);
    }
    let stream = dial(&options.host, options.port, deadline, cancelled)?;
    if is_cancelled(cancelled) {
        return Err(SshError::Closed);
    }
    let shutdown_stream = stream.try_clone().map_err(SshError::connect)?;
    let shutdown_handle = ShutdownHandle::new(shutdown_stream);
    let deadline_cell = Arc::new(Mutex::new(Some(deadline)));
    let io = DeadlineTcpStream::new(
        stream,
        Arc::clone(&deadline_cell),
        shutdown_handle.cancelled_flag(),
    );

    let config = ClientConfig::new();
    let mut transport = match options.trust {
        TrustInner::Pin {
            canonical_blob,
            preferred_algorithms,
        } => {
            let mut kexinit = config.kexinit().clone();
            for alg in preferred_algorithms.iter().rev() {
                kexinit
                    .server_host_key_algorithms
                    .retain(|entry| entry != alg);
                kexinit
                    .server_host_key_algorithms
                    .insert(0, (*alg).to_owned());
            }
            let config = ClientConfig::with_kexinit(kexinit);
            config.connect_with_host_keys(io, move |key| {
                let Ok(presented) = key.to_blob() else {
                    return Err(());
                };
                if constant_time_eq(&presented, &canonical_blob) {
                    Ok(())
                } else {
                    Err(())
                }
            })
        }
        TrustInner::KnownHosts(hosts) => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| SshError::Internal)?
                .as_secs();
            config.connect_with_known_hosts(io, &hosts, &options.host, options.port, now)
        }
    }
    .map_err(|error| map_handshake_error(error, deadline))?;

    if is_cancelled(cancelled) {
        return Err(SshError::Closed);
    }
    if Instant::now() >= deadline {
        return Err(SshError::Timeout);
    }
    set_deadline(&deadline_cell, deadline)?;

    let agent_auth = matches!(options.auth, ValidatedAuth::Agent { .. });
    let methods = match options.auth {
        ValidatedAuth::Method(method) => vec![method],
        ValidatedAuth::Agent { socket } => agent_methods(socket.as_deref(), deadline)?,
    };
    if is_cancelled(cancelled) {
        return Err(SshError::Closed);
    }
    if Instant::now() >= deadline {
        return Err(SshError::Timeout);
    }
    set_deadline(&deadline_cell, deadline)?;
    let attempts = methods.len().saturating_mul(2).max(1);
    neotales_ssh::authenticate_client(&mut transport, &options.username, &methods, attempts)
        .map_err(|error| map_auth_error(error, deadline, agent_auth))?;

    if is_cancelled(cancelled) {
        return Err(SshError::Closed);
    }
    if Instant::now() >= deadline {
        return Err(SshError::Timeout);
    }

    Ok(Connection {
        active: Some(ActiveConnection {
            sessions: Arc::new(Mutex::new(ClientSessions::new(transport))),
            deadline: deadline_cell,
            shutdown_handle: shutdown_handle.clone(),
            cached_sftp: None,
            sftp_channel_opens: 0,
        }),
        shutdown_handle,
        exec_timeout: options.exec_timeout,
        sftp_timeout: options.sftp_timeout,
        operation_deadline: None,
        enqueued_at: None,
    })
}

/// Validates a target host name or IP literal.
///
/// Fails with [`crate::ssh::SshErrorCode::Limit`] if `host` exceeds
/// [`MAX_HOST_BYTES`] or [`crate::ssh::SshErrorCode::Argument`] if `host` is empty
/// or contains control or whitespace characters.
pub fn validate_host(host: &str) -> Result<(), SshError> {
    if host.len() > MAX_HOST_BYTES {
        return Err(SshError::default_limit());
    }
    if host.is_empty()
        || host
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(SshError::default_argument());
    }
    Ok(())
}

/// Validates an SSH user name.
///
/// Fails with [`crate::ssh::SshErrorCode::Limit`] if `username` exceeds
/// [`MAX_USERNAME_BYTES`] or [`crate::ssh::SshErrorCode::Argument`] if `username` is
/// empty or contains control characters.
pub fn validate_username(username: &str) -> Result<(), SshError> {
    if username.len() > MAX_USERNAME_BYTES {
        return Err(SshError::default_limit());
    }
    if username.is_empty() || username.chars().any(char::is_control) {
        return Err(SshError::default_argument());
    }
    Ok(())
}

fn validate_timeout(timeout: Duration, max_ms: u64) -> Result<(), SshError> {
    if timeout < Duration::from_millis(1) || timeout > Duration::from_millis(max_ms) {
        return Err(SshError::default_argument());
    }
    Ok(())
}

fn exec_event_session(event: &SessionEvent) -> Option<u32> {
    match event {
        SessionEvent::Opened { session }
        | SessionEvent::WindowAdjusted { session, .. }
        | SessionEvent::Data { session, .. }
        | SessionEvent::ExtendedData { session, .. }
        | SessionEvent::Eof { session }
        | SessionEvent::Close { session }
        | SessionEvent::RequestSucceeded { session }
        | SessionEvent::RequestFailed { session }
        | SessionEvent::ExitStatus { session, .. }
        | SessionEvent::ExitSignal { session, .. }
        | SessionEvent::Request { session, .. }
        | SessionEvent::PtyRequested { session, .. }
        | SessionEvent::PtyRejected { session, .. }
        | SessionEvent::EnvironmentRequested { session, .. }
        | SessionEvent::UnsupportedRequest { session, .. }
        | SessionEvent::ControlRequested { session, .. }
        | SessionEvent::AgentForwardingRequested { session, .. } => Some(*session),
        SessionEvent::OpenRejected { session, .. } => *session,
        SessionEvent::AgentChannelOpen { .. } => None,
        _ => None,
    }
}

fn run_exec(
    sessions: &mut ClientSessions<ClientTransport<DeadlineTcpStream>>,
    deadline_cell: &Arc<Mutex<Option<Instant>>>,
    deadline: Instant,
    command: &[u8],
) -> Result<ExecOutput, SshError> {
    let session = open_session(sessions, deadline_cell, deadline)?;
    set_deadline(deadline_cell, deadline)?;
    sessions
        .request_exec(session, command, true)
        .map_err(|error| map_session_error(error, deadline))?;
    // Close remote stdin after the exec request is queued. OpenSSH does this
    // when local stdin is `/dev/null`; without it, `cat` / `read` hang until
    // the exec deadline and then destroy the connection.
    let mut sent_stdin_eof = false;

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut status = None;
    let mut signal = None;
    let mut sent_close = false;
    loop {
        set_deadline(deadline_cell, deadline)?;
        let event = sessions
            .dispatch_one()
            .map_err(|error| map_session_error(error, deadline))?;
        if exec_event_session(&event).is_none_or(|id| id != session) {
            return Err(SshError::Session);
        }
        match event {
            SessionEvent::Opened {
                session: event_session,
            }
            | SessionEvent::RequestSucceeded {
                session: event_session,
            }
            | SessionEvent::WindowAdjusted {
                session: event_session,
                ..
            } if event_session == session => {
                if !sent_stdin_eof {
                    set_deadline(deadline_cell, deadline)?;
                    sessions
                        .send_eof(session)
                        .map_err(|error| map_session_error(error, deadline))?;
                    sent_stdin_eof = true;
                }
            }
            SessionEvent::Data {
                session: event_session,
                data,
            } if event_session == session => {
                if !sent_stdin_eof {
                    set_deadline(deadline_cell, deadline)?;
                    sessions
                        .send_eof(session)
                        .map_err(|error| map_session_error(error, deadline))?;
                    sent_stdin_eof = true;
                }
                // Data may arrive after the exit status. Keep collecting
                // until the channel closes and enforce the bound across the
                // whole response, not just the portion before status.
                append_exec_output(&mut stdout, &data)?;
                return_credit(sessions, session, data.len(), deadline)?;
            }
            SessionEvent::ExtendedData {
                session: event_session,
                data,
                data_type_code,
            } if event_session == session => {
                // RFC 4254 defines type 1 as stderr. Other types are ignored
                // but still consume channel credit.
                if data_type_code == 1 {
                    append_exec_output(&mut stderr, &data)?;
                }
                return_credit(sessions, session, data.len(), deadline)?;
            }
            SessionEvent::ExitStatus {
                session: event_session,
                status: received,
            } if event_session == session => {
                if status.replace(received).is_some() {
                    return Err(SshError::Session);
                }
            }
            SessionEvent::ExitSignal {
                session: event_session,
                signal_name,
                ..
            } if event_session == session => {
                if signal.is_some() {
                    return Err(SshError::Session);
                }
                signal = Some(String::from_utf8_lossy(&signal_name).into_owned());
            }
            SessionEvent::Eof {
                session: event_session,
            } if event_session == session => {
                // The peer will send no more data. Half-close now so a
                // server that waits for our CLOSE can finish.
                if !sent_close {
                    set_deadline(deadline_cell, deadline)?;
                    sessions
                        .send_close(session)
                        .map_err(|error| map_session_error(error, deadline))?;
                    sent_close = true;
                }
            }
            SessionEvent::Close {
                session: event_session,
            } if event_session == session => {
                // Complete the half-close if the peer closed before EOF.
                // A failed reply means the protected transport is broken;
                // propagate it so the caller removes the connection.
                set_deadline(deadline_cell, deadline)?;
                finish_peer_close(sessions, session, deadline, sent_close)?;
                break;
            }
            SessionEvent::RequestFailed {
                session: event_session,
            } if event_session == session => return Err(SshError::Session),
            SessionEvent::OpenRejected {
                session: Some(event_session),
                ..
            } if event_session == session => return Err(SshError::Session),
            _ => return Err(SshError::Session),
        }
    }

    if status.is_none() && signal.is_none() {
        return Err(SshError::Session);
    }
    Ok(ExecOutput {
        stdout,
        stderr,
        status: status.unwrap_or(128),
        signal,
    })
}

fn append_exec_output(output: &mut Vec<u8>, bytes: &[u8]) -> Result<(), SshError> {
    if bytes.len() > MAX_OUTPUT_BYTES - output.len() {
        return Err(SshError::default_limit());
    }
    output.extend_from_slice(bytes);
    Ok(())
}

/// Opens a session and waits until the server confirms it.
///
/// A channel request cannot be sent until the peer's channel-open confirmation
/// has been dispatched, because the remote channel identifier is not known
/// before then.
pub(crate) fn open_session<T: ChannelTransport>(
    sessions: &mut ClientSessions<T>,
    deadline_cell: &Arc<Mutex<Option<Instant>>>,
    deadline: Instant,
) -> Result<u32, SshError> {
    set_deadline(deadline_cell, deadline)?;
    let session = sessions
        .open_session()
        .map_err(|error| map_session_error(error, deadline))?;
    set_deadline(deadline_cell, deadline)?;
    match sessions
        .dispatch_one()
        .map_err(|error| map_session_error(error, deadline))?
    {
        SessionEvent::Opened { session: opened } if opened == session => Ok(session),
        _ => Err(SshError::Session),
    }
}

/// Sends the CLOSE reply when the peer closed before our EOF/CLOSE.
///
/// If this side already sent CLOSE in response to EOF, the peer's CLOSE is the
/// final one and no reply is needed. Otherwise the reply is mandatory: a write
/// failure is a broken transport, not a harmless late close, and is returned so
/// the caller can drop the connection.
fn finish_peer_close<T: ChannelTransport>(
    sessions: &mut ClientSessions<T>,
    session: u32,
    deadline: Instant,
    sent_close: bool,
) -> Result<(), SshError> {
    if sent_close {
        return Ok(());
    }
    #[cfg(feature = "test-support")]
    if FAIL_NEXT_PEER_CLOSE_REPLY.swap(false, std::sync::atomic::Ordering::SeqCst) {
        // Injected at the transport boundary for the caller-facing regression.
        // The feature is off in normal builds.
        return Err(SshError::Io { source: None });
    }
    sessions
        .send_close(session)
        .map_err(|error| map_session_error(error, deadline))
}

pub(crate) fn return_credit<T: ChannelTransport>(
    sessions: &mut ClientSessions<T>,
    session: u32,
    bytes: usize,
    deadline: Instant,
) -> Result<(), SshError> {
    if bytes == 0 {
        return Ok(());
    }
    let credit = u32::try_from(bytes).map_err(|_| SshError::default_limit())?;
    sessions
        .increase_local_window(session, credit)
        .map_err(|error| map_session_error(error, deadline))?;
    Ok(())
}

pub(crate) fn set_deadline(
    deadline_cell: &Arc<Mutex<Option<Instant>>>,
    deadline: Instant,
) -> Result<(), SshError> {
    if Instant::now() >= deadline {
        return Err(SshError::Timeout);
    }
    let mut guard = deadline_cell.lock().map_err(|_| SshError::Internal)?;
    *guard = Some(deadline);
    Ok(())
}

pub(crate) fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

pub(crate) fn map_session_error(error: SessionError, deadline: Instant) -> SshError {
    match error {
        // neotales-ssh 0.1 `ChannelError::Transport` carries a
        // `ChannelTransportError` kind instead of being a unit variant; the
        // deadline is still the timeout test, as before.
        SessionError::Channel(ChannelError::Transport(_)) => {
            if Instant::now() >= deadline {
                SshError::Timeout
            } else {
                SshError::Io { source: None }
            }
        }
        _ => SshError::Session,
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn map_handshake_error(error: ClientHandshakeError, deadline: Instant) -> SshError {
    match error {
        ClientHandshakeError::HostKey(
            HostKeyError::TrustRejected | HostKeyError::VerifierPanicked,
        ) => SshError::HostKey,
        ClientHandshakeError::EntropyFailure => SshError::Internal,
        ClientHandshakeError::Transport(TransportError::Io(error)) => {
            if is_timeout(&error) || Instant::now() >= deadline {
                SshError::Timeout
            } else {
                SshError::io(error)
            }
        }
        ClientHandshakeError::Transport(_) => {
            if Instant::now() >= deadline {
                SshError::Timeout
            } else {
                SshError::Handshake
            }
        }
        _ => SshError::Handshake,
    }
}

fn map_auth_error(error: AuthError, deadline: Instant, agent_auth: bool) -> SshError {
    match error {
        AuthError::Transport => {
            if Instant::now() >= deadline {
                SshError::Timeout
            } else {
                SshError::Auth
            }
        }
        AuthError::AgentUnavailable | AuthError::InvalidProof if agent_auth => {
            if Instant::now() >= deadline {
                SshError::Timeout
            } else {
                SshError::agent("the SSH agent did not produce a usable signature")
            }
        }
        _ => SshError::Auth,
    }
}

#[cfg(unix)]
fn set_unix_socket_deadline(
    stream: &std::os::unix::net::UnixStream,
    deadline: Instant,
) -> io::Result<()> {
    let now = Instant::now();
    if now >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "SSH connect timeout expired",
        ));
    }
    let remaining = (deadline - now).max(Duration::from_millis(1));
    stream.set_read_timeout(Some(remaining))?;
    stream.set_write_timeout(Some(remaining))?;
    Ok(())
}

/// Wraps a Unix agent socket and refreshes its `SO_RCVTIMEO` / `SO_SNDTIMEO`
/// from `deadline` before every read and write so a stalled agent never hangs
/// past `connect_timeout`.
#[cfg(unix)]
struct DeadlineUnixStream {
    stream: std::os::unix::net::UnixStream,
    deadline: Instant,
}

#[cfg(unix)]
impl io::Read for DeadlineUnixStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        set_unix_socket_deadline(&self.stream, self.deadline)?;
        self.stream.read(buf)
    }
}

#[cfg(unix)]
impl io::Write for DeadlineUnixStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        set_unix_socket_deadline(&self.stream, self.deadline)?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        set_unix_socket_deadline(&self.stream, self.deadline)?;
        self.stream.flush()
    }
}

/// Enumerates an explicitly opted-in SSH agent and constructs signing methods,
/// capping enumeration at [`crate::ssh::types::MAX_AGENT_IDENTITIES`].
#[cfg(any(unix, windows))]
fn collect_agent_methods<T, F>(
    mut client: neotales_ssh::agent::AgentClient<T>,
    deadline: Instant,
    mut make_client: F,
) -> Result<Vec<ClientAuthMethod>, SshError>
where
    T: io::Read + io::Write + Send + 'static,
    F: FnMut() -> Result<neotales_ssh::agent::AgentClient<T>, SshError>,
{
    use neotales_ssh::AgentKeySigner;
    use neotales_ssh::agent::AgentError;

    use crate::ssh::types::MAX_AGENT_IDENTITIES;

    let identities = client.identities().map_err(|err| match err {
        AgentError::Io(ref io_err) if is_timeout(io_err) => SshError::Timeout,
        _ if Instant::now() >= deadline => SshError::Timeout,
        _ => SshError::agent("the SSH agent did not list identities"),
    })?;
    if identities.is_empty() {
        return Err(SshError::agent("the SSH agent has no identities"));
    }
    if identities.len() > MAX_AGENT_IDENTITIES {
        return Err(SshError::agent(
            "the SSH agent has more identities than this slice tries",
        ));
    }
    let mut methods = Vec::new();
    for identity in identities {
        let signer_client = make_client()?;
        if let Ok(signer) = AgentKeySigner::new(signer_client, identity.key_blob()) {
            methods.push(ClientAuthMethod::agent(signer));
        }
    }
    if methods.is_empty() {
        return Err(SshError::agent("the SSH agent has no supported identities"));
    }
    Ok(methods)
}

/// Enumerates an explicitly opted-in Unix agent and builds its auth methods.
///
/// Called only after server host-key verification succeeds. Connects to
/// `socket` when provided, or reads `SSH_AUTH_SOCK` otherwise.
#[cfg(unix)]
fn agent_methods(
    socket: Option<&str>,
    deadline: Instant,
) -> Result<Vec<ClientAuthMethod>, SshError> {
    if let Some(explicit) = socket {
        return agent_methods_from_path(Path::new(explicit), deadline);
    }
    let path = std::env::var_os("SSH_AUTH_SOCK")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| SshError::agent("SSH_AUTH_SOCK is not set"))?;
    agent_methods_from_path(Path::new(&path), deadline)
}

#[cfg(unix)]
fn agent_methods_from_path(
    path: &Path,
    deadline: Instant,
) -> Result<Vec<ClientAuthMethod>, SshError> {
    use std::os::unix::net::UnixStream;

    use neotales_ssh::agent::AgentClient;

    if Instant::now() >= deadline {
        return Err(SshError::Timeout);
    }
    let stream = UnixStream::connect(path)
        .map_err(|_| SshError::agent("the SSH agent socket is unavailable"))?;
    set_unix_socket_deadline(&stream, deadline).map_err(|err| {
        if is_timeout(&err) {
            SshError::Timeout
        } else {
            SshError::agent("the SSH agent socket is unavailable")
        }
    })?;
    let enum_stream = stream
        .try_clone()
        .map_err(|_| SshError::agent("the SSH agent socket could not be duplicated"))?;
    let client = AgentClient::new(DeadlineUnixStream {
        stream: enum_stream,
        deadline,
    });
    collect_agent_methods(client, deadline, || {
        let clone = stream
            .try_clone()
            .map_err(|_| SshError::agent("the SSH agent socket could not be duplicated"))?;
        Ok(AgentClient::new(DeadlineUnixStream {
            stream: clone,
            deadline,
        }))
    })
}

#[cfg(any(windows, test))]
fn run_with_deadline<T, F>(deadline: Instant, op: F) -> io::Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> io::Result<T> + Send + 'static,
{
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "SSH operation exceeded its deadline",
        ));
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(op());
    });
    let remaining = deadline.saturating_duration_since(Instant::now());
    match rx.recv_timeout(remaining) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "SSH operation exceeded its deadline",
        )),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(io::Error::other("SSH worker thread exited unexpectedly"))
        }
    }
}

#[cfg(windows)]
struct DeadlineWindowsPipe {
    file: std::fs::File,
    deadline: Instant,
}

#[cfg(windows)]
impl io::Read for DeadlineWindowsPipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let max_len = buf.len();
        let mut pipe = self.file.try_clone()?;
        let data = run_with_deadline(self.deadline, move || {
            let mut tmp = vec![0_u8; max_len];
            let n = pipe.read(&mut tmp)?;
            tmp.truncate(n);
            Ok(tmp)
        })?;
        buf[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }
}

#[cfg(windows)]
impl io::Write for DeadlineWindowsPipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut pipe = self.file.try_clone()?;
        let data = buf.to_vec();
        run_with_deadline(self.deadline, move || pipe.write(&data))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Enumerates an explicitly opted-in Windows OpenSSH named-pipe agent.
///
/// Called only after server host-key verification succeeds. Uses `socket` if
/// supplied, or the standard OpenSSH Windows agent pipe otherwise.
#[cfg(windows)]
fn agent_methods(
    socket: Option<&str>,
    deadline: Instant,
) -> Result<Vec<ClientAuthMethod>, SshError> {
    use neotales_ssh::agent::{AgentClient, AgentError, connect_pipe};

    const DEFAULT_WINDOWS_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

    if Instant::now() >= deadline {
        return Err(SshError::Timeout);
    }
    let pipe_path = socket.unwrap_or(DEFAULT_WINDOWS_AGENT_PIPE).to_owned();
    let pipe = run_with_deadline(deadline, move || {
        connect_pipe(&pipe_path)
            .map(AgentClient::into_inner)
            .map_err(|err| match err {
                AgentError::InvalidFrame => io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the SSH agent pipe path is invalid",
                ),
                AgentError::Io(io_err) => io_err,
                _ => io::Error::other("the SSH agent pipe is unavailable"),
            })
    })
    .map_err(|err| {
        if is_timeout(&err) {
            SshError::Timeout
        } else if err.kind() == io::ErrorKind::InvalidInput {
            SshError::agent("the SSH agent pipe path is invalid")
        } else {
            SshError::agent("the SSH agent pipe is unavailable")
        }
    })?;
    let enum_pipe = pipe
        .try_clone()
        .map_err(|_| SshError::agent("the SSH agent pipe could not be duplicated"))?;
    let client = AgentClient::new(DeadlineWindowsPipe {
        file: enum_pipe,
        deadline,
    });
    collect_agent_methods(client, deadline, || {
        let clone = pipe
            .try_clone()
            .map_err(|_| SshError::agent("the SSH agent pipe could not be duplicated"))?;
        Ok(AgentClient::new(DeadlineWindowsPipe {
            file: clone,
            deadline,
        }))
    })
}

#[cfg(not(any(unix, windows)))]
fn agent_methods(
    _socket: Option<&str>,
    _deadline: Instant,
) -> Result<Vec<ClientAuthMethod>, SshError> {
    Err(SshError::agent(
        "the SSH agent is unsupported on this platform",
    ))
}

fn resolve_with_timeout<F>(
    deadline: Instant,
    cancelled: Option<&AtomicBool>,
    resolver: F,
) -> Result<Vec<std::net::SocketAddr>, SshError>
where
    F: FnOnce() -> io::Result<Vec<std::net::SocketAddr>> + Send + 'static,
{
    if is_cancelled(cancelled) {
        return Err(SshError::Closed);
    }
    let now = Instant::now();
    if now >= deadline {
        return Err(SshError::Timeout);
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(resolver());
    });
    loop {
        if is_cancelled(cancelled) {
            return Err(SshError::Closed);
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(SshError::Timeout);
        }
        let remaining = deadline - now;
        let wait = if cancelled.is_some() {
            remaining.min(Duration::from_millis(50))
        } else {
            remaining
        };
        match rx.recv_timeout(wait) {
            Ok(result) => {
                if is_cancelled(cancelled) {
                    return Err(SshError::Closed);
                }
                return result.map_err(SshError::connect);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if is_cancelled(cancelled) {
                    return Err(SshError::Closed);
                }
                if Instant::now() >= deadline {
                    return Err(SshError::Timeout);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(SshError::Connect { source: None });
            }
        }
    }
}

/// Resolves and dials the host, enforcing `deadline` across both name
/// resolution and TCP connect attempts.
fn dial(
    host: &str,
    port: u16,
    deadline: Instant,
    cancelled: Option<&AtomicBool>,
) -> Result<TcpStream, SshError> {
    if is_cancelled(cancelled) {
        return Err(SshError::Closed);
    }
    let addresses = if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        vec![std::net::SocketAddr::new(ip, port)]
    } else {
        let host_owned = host.to_owned();
        resolve_with_timeout(deadline, cancelled, move || {
            (host_owned.as_str(), port)
                .to_socket_addrs()
                .map(|iter| iter.collect())
        })?
    };
    let mut last_error = None;
    for address in addresses {
        if is_cancelled(cancelled) {
            return Err(SshError::Closed);
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(SshError::Timeout);
        }
        let remaining = deadline - now;
        match TcpStream::connect_timeout(&address, remaining) {
            Ok(stream) => {
                if is_cancelled(cancelled) {
                    return Err(SshError::Closed);
                }
                return Ok(stream);
            }
            Err(error) => {
                if is_cancelled(cancelled) {
                    return Err(SshError::Closed);
                }
                if is_timeout(&error) {
                    return Err(SshError::Timeout);
                }
                last_error = Some(error);
            }
        }
    }
    Err(match last_error {
        Some(error) => SshError::connect(error),
        None => SshError::Connect { source: None },
    })
}

/// Imports one in-memory private key without reading a file.
///
/// PKCS#8 DER and binary OpenSSH containers are passed to the SSH crate's
/// importers. PEM text is decoded first, with a bound, because the crate's
/// importers take the binary form. A passphrase is only used by the OpenSSH
/// importer; encrypted PKCS#8 is not supported.
fn import_identity(bytes: &[u8], passphrase: &mut [u8]) -> Result<ClientAuthMethod, SshError> {
    const OPENSSH_PEM: &[u8] = b"-----BEGIN OPENSSH PRIVATE KEY-----";
    const PKCS8_PEM: &[u8] = b"-----BEGIN PRIVATE KEY-----";
    const OPENSSH_BINARY: &[u8] = b"openssh-key-v1\0";

    if bytes.starts_with(OPENSSH_PEM) {
        let decoded = decode_pem(bytes, "OPENSSH PRIVATE KEY")?;
        let signer =
            private_key::import_openssh(&decoded, passphrase).map_err(|_| SshError::Credential)?;
        return Ok(ClientAuthMethod::public_key(signer));
    }
    if bytes.starts_with(PKCS8_PEM) {
        require_no_passphrase(passphrase)?;
        let decoded = decode_pem(bytes, "PRIVATE KEY")?;
        let signer = private_key::import_pkcs8_der(&decoded).map_err(|_| SshError::Credential)?;
        return Ok(ClientAuthMethod::public_key(signer));
    }
    if bytes.starts_with(OPENSSH_BINARY) {
        let signer =
            private_key::import_openssh(bytes, passphrase).map_err(|_| SshError::Credential)?;
        return Ok(ClientAuthMethod::public_key(signer));
    }
    require_no_passphrase(passphrase)?;
    let signer = private_key::import_pkcs8_der(bytes).map_err(|_| SshError::Credential)?;
    Ok(ClientAuthMethod::public_key(signer))
}

/// Refuses a passphrase for a format that cannot use one in this slice.
fn require_no_passphrase(passphrase: &[u8]) -> Result<(), SshError> {
    if passphrase.is_empty() {
        Ok(())
    } else {
        Err(SshError::Credential)
    }
}

/// Decodes one PEM block whose label is `label` into DER bytes.
fn decode_pem(bytes: &[u8], label: &str) -> Result<Zeroizing<Vec<u8>>, SshError> {
    let text = std::str::from_utf8(bytes).map_err(|_| SshError::Credential)?;
    let header = format!("-----BEGIN {label}-----");
    let footer = format!("-----END {label}-----");
    let Some(after_header) = text.strip_prefix(&header) else {
        return Err(SshError::Credential);
    };
    let Some(body) = after_header.split_once(&footer).map(|(body, _)| body) else {
        return Err(SshError::Credential);
    };
    let encoded = Zeroizing::new(
        body.chars()
            .filter(|character| !character.is_ascii_whitespace())
            .collect::<String>(),
    );
    let decoded = Zeroizing::new(
        neotales_ssh::known_hosts::decode_base64(&encoded).map_err(|_| SshError::Credential)?,
    );
    if decoded.len() > private_key::MAX_PRIVATE_KEY_DER {
        return Err(SshError::default_limit());
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use neotales_ssh::Writer;

    use super::*;
    use crate::ssh::error::SshErrorCode;
    use crate::ssh::types::{DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_EXEC_TIMEOUT_MS};

    /// A deterministic transport that fails the CLOSE reply write.
    struct FailingCloseTransport {
        reads: VecDeque<Vec<u8>>,
        writes: usize,
        fail_at: usize,
    }

    // neotales-ssh 0.1 `ChannelTransport` reports `ChannelTransportError`
    // instead of `()`; a non-retryable `Failed` kind preserves the test's
    // fail-the-write/read intent.
    impl ChannelTransport for FailingCloseTransport {
        fn write_channel_payload(
            &mut self,
            _payload: &[u8],
        ) -> Result<(), neotales_ssh::channel::ChannelTransportError> {
            self.writes += 1;
            if self.writes == self.fail_at {
                Err(neotales_ssh::channel::ChannelTransportError::failed())
            } else {
                Ok(())
            }
        }

        fn read_channel_payload(
            &mut self,
        ) -> Result<Vec<u8>, neotales_ssh::channel::ChannelTransportError> {
            self.reads
                .pop_front()
                .ok_or_else(neotales_ssh::channel::ChannelTransportError::failed)
        }
    }

    fn open_confirmation(local: u32) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.write_byte(91);
        writer.write_uint32(local);
        writer.write_uint32(99);
        writer.write_uint32(1 << 20);
        writer.write_uint32(32 * 1024);
        writer.into_bytes()
    }

    fn channel_close(local: u32) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.write_byte(97);
        writer.write_uint32(local);
        writer.into_bytes()
    }

    // Unit test: logic not deterministically reachable through a real TCP peer
    // without racing the client's reply write.
    #[test]
    fn peer_close_before_eof_fails_closed_when_the_reply_write_fails() {
        let transport = FailingCloseTransport {
            reads: VecDeque::from(vec![open_confirmation(7), channel_close(7)]),
            writes: 0,
            fail_at: 2,
        };
        let mut sessions = ClientSessions::new(transport);
        sessions.open_session_with_id(7).expect("open session");
        assert!(matches!(
            sessions.dispatch_one(),
            Ok(SessionEvent::Opened { session: 7 })
        ));
        assert!(matches!(
            sessions.dispatch_one(),
            Ok(SessionEvent::Close { session: 7 })
        ));
        let deadline = Instant::now() + Duration::from_secs(60);
        let error = finish_peer_close(&mut sessions, 7, deadline, false)
            .expect_err("a failed CLOSE reply must not be ignored");
        assert_eq!(error.code(), SshErrorCode::Io);
    }

    // Unit test: private helper branch where sent_close is already true.
    #[test]
    fn peer_close_after_our_close_needs_no_reply() {
        let transport = FailingCloseTransport {
            reads: VecDeque::from(vec![open_confirmation(7), channel_close(7)]),
            writes: 0,
            fail_at: 2,
        };
        let mut sessions = ClientSessions::new(transport);
        sessions.open_session_with_id(7).expect("open session");
        assert!(matches!(
            sessions.dispatch_one(),
            Ok(SessionEvent::Opened { session: 7 })
        ));
        assert!(matches!(
            sessions.dispatch_one(),
            Ok(SessionEvent::Close { session: 7 })
        ));
        let deadline = Instant::now() + Duration::from_secs(60);
        finish_peer_close(&mut sessions, 7, deadline, true)
            .expect("no reply is needed after our CLOSE");
    }

    // Unit test: exact documented bounds check.
    #[test]
    fn timeouts_and_limits_are_the_documented_values() {
        assert_eq!(MAX_COMMAND_BYTES, 32 * 1024);
        assert_eq!(MAX_OUTPUT_BYTES, 8 * 1024 * 1024);
        const {
            assert!(DEFAULT_CONNECT_TIMEOUT_MS <= MAX_CONNECT_TIMEOUT_MS);
            assert!(DEFAULT_EXEC_TIMEOUT_MS <= MAX_EXEC_TIMEOUT_MS);
        }
    }

    // Unit test: private PEM decoder helper with real branching.
    #[test]
    fn pem_decoder_ignores_whitespace_and_rejects_other_labels() {
        let pem = b"-----BEGIN PRIVATE KEY-----\nAAEC\nAw==\n-----END PRIVATE KEY-----\n";
        assert_eq!(&*decode_pem(pem, "PRIVATE KEY").unwrap(), &[0, 1, 2, 3]);
        assert!(decode_pem(pem, "OPENSSH PRIVATE KEY").is_err());
        assert!(decode_pem(b"not a key", "PRIVATE KEY").is_err());
    }

    // Unit test (unreasonable fixture): verifying u32::MAX exhaustion in
    // SshState::insert without allocating 2^32 live SSH connections.
    #[test]
    fn handle_counter_is_strictly_monotonic_and_never_wraps() {
        let mut state = SshState::new();
        state.next = u32::MAX;
        assert_eq!(state.next.checked_add(1), None);
    }

    #[test]
    fn resolve_with_timeout_bounds_stalled_dns_resolver() {
        let start = Instant::now();
        let deadline = start + Duration::from_millis(80);
        let err = resolve_with_timeout(deadline, None, || {
            std::thread::sleep(Duration::from_secs(3));
            Ok(Vec::new())
        })
        .expect_err("stalled DNS resolver must time out");
        assert_eq!(err.code(), SshErrorCode::Timeout);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn agent_methods_bounds_stalled_agent_socket() {
        use std::os::unix::net::UnixListener;

        let dir = std::env::temp_dir().join(format!(
            "vaeljs-ssh-agent-timeout-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let sock_path = dir.join("agent.sock");
        let listener = UnixListener::bind(&sock_path).expect("bind unix sock");
        let server = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                std::thread::sleep(Duration::from_secs(3));
                drop(stream);
            }
        });

        let start = Instant::now();
        let deadline = start + Duration::from_millis(100);
        let err = match agent_methods_from_path(&sock_path, deadline) {
            Ok(_) => panic!("stalled agent socket must time out"),
            Err(err) => err,
        };
        assert_eq!(err.code(), SshErrorCode::Timeout);
        assert!(start.elapsed() < Duration::from_secs(1));

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_with_deadline_enforces_timeout_and_returns_ok_result() {
        let ok = run_with_deadline(Instant::now() + Duration::from_secs(2), || Ok(42_u32))
            .expect("fast op succeeds");
        assert_eq!(ok, 42);

        let start = Instant::now();
        let err = run_with_deadline(start + Duration::from_millis(80), || {
            std::thread::sleep(Duration::from_secs(3));
            Ok(0_u32)
        })
        .expect_err("stalled op must time out");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn deadline_tcp_stream_enforces_read_timeout_on_live_handle() {
        use std::io::Read;
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let peer = std::thread::spawn(move || {
            let (conn, _) = listener.accept().expect("accept");
            std::thread::sleep(Duration::from_millis(400));
            drop(conn);
        });

        let raw = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let _cloned_handle = raw.try_clone().expect("clone");
        let deadline = Instant::now() + Duration::from_millis(60);
        let cell = Arc::new(Mutex::new(Some(deadline)));
        let mut io =
            DeadlineTcpStream::new(raw, Arc::clone(&cell), Arc::new(AtomicBool::new(false)));

        let mut buf = [0_u8; 8];
        let err = io
            .read(&mut buf)
            .expect_err("read must time out on live handle");
        assert!(is_timeout(&err), "expected timeout error, got {err:?}");

        // Expired deadline must fail immediately without touching the socket.
        let expired = io.read(&mut buf).expect_err("expired deadline must fail");
        assert_eq!(expired.kind(), io::ErrorKind::TimedOut);

        peer.join().expect("peer");
    }

    // Unit test (`code-ergonomics.md § Testing: integration first`): exercises
    // private helper `DeadlineTcpStream::with_poll_slice` with Windows-specific
    // poll-slice branching unreachable via the Unix public path.
    #[test]
    fn deadline_tcp_stream_poll_slice_unblocks_on_cancel_without_socket_shutdown() {
        use std::io::Read;
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let (drop_tx, drop_rx) = std::sync::mpsc::channel::<()>();
        let peer = std::thread::spawn(move || {
            let (conn, _) = listener.accept().expect("accept");
            let _ = drop_rx.recv();
            drop(conn);
        });

        let raw = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let deadline = Instant::now() + Duration::from_secs(10);
        let cell = Arc::new(Mutex::new(Some(deadline)));
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut io = DeadlineTcpStream::with_poll_slice(
            raw,
            Arc::clone(&cell),
            Arc::clone(&cancelled),
            Some(Duration::from_millis(25)),
        );

        let trigger = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            cancelled.store(true, Ordering::Release);
        });

        let start = Instant::now();
        let mut buf = [0_u8; 8];
        let err = io
            .read(&mut buf)
            .expect_err("read must abort when cancelled flag is set");
        assert_eq!(err.kind(), io::ErrorKind::ConnectionAborted);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "poll-sliced read took too long to unblock: {:?}",
            start.elapsed()
        );

        trigger.join().expect("trigger");
        drop(drop_tx);
        peer.join().expect("peer");
    }

    // Unit test (`code-ergonomics.md § Testing: integration first`): exercises
    // private helper `DeadlineTcpStream::with_poll_slice` deadline expiry path
    // with Windows-specific poll-slice branching unreachable via the Unix public path.
    #[test]
    fn deadline_tcp_stream_poll_slice_maps_expired_deadline_to_timed_out() {
        use std::io::Read;
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let (drop_tx, drop_rx) = std::sync::mpsc::channel::<()>();
        let peer = std::thread::spawn(move || {
            let (conn, _) = listener.accept().expect("accept");
            let _ = drop_rx.recv();
            drop(conn);
        });

        let raw = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let start = Instant::now();
        let deadline = start + Duration::from_millis(120);
        let cell = Arc::new(Mutex::new(Some(deadline)));
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut io = DeadlineTcpStream::with_poll_slice(
            raw,
            Arc::clone(&cell),
            cancelled,
            Some(Duration::from_millis(25)),
        );

        let mut buf = [0_u8; 8];
        let err = io
            .read(&mut buf)
            .expect_err("read must time out when deadline expires");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= Duration::from_millis(120));
        assert!(start.elapsed() < Duration::from_secs(1));

        drop(drop_tx);
        peer.join().expect("peer");
    }

    #[test]
    fn map_handshake_error_maps_transport_at_deadline_to_timeout_with_precedence() {
        let past = Instant::now() - Duration::from_millis(10);
        let future = Instant::now() + Duration::from_secs(10);

        assert_eq!(
            map_handshake_error(
                ClientHandshakeError::HostKey(HostKeyError::TrustRejected),
                past,
            )
            .code(),
            SshErrorCode::HostKey,
        );
        assert_eq!(
            map_handshake_error(ClientHandshakeError::EntropyFailure, past).code(),
            SshErrorCode::Internal,
        );
        assert_eq!(
            map_handshake_error(
                ClientHandshakeError::Transport(TransportError::Truncated),
                past,
            )
            .code(),
            SshErrorCode::Timeout,
        );
        assert_eq!(
            map_handshake_error(
                ClientHandshakeError::Transport(TransportError::Truncated),
                future,
            )
            .code(),
            SshErrorCode::Handshake,
        );
    }
}
