//! Synchronous SFTP v3 operations over an authenticated SSH session channel.

use std::collections::VecDeque;
#[allow(unused_imports)]
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use neotales_ssh::ClientTransport;
use neotales_ssh::channel::MAX_CHANNEL_DATA_SIZE;
use neotales_ssh::session::{ClientSessions, SessionEvent};
use neotales_ssh::sftp::{
    SSH_FX_CONNECTION_LOST, SSH_FX_FILE_ALREADY_EXISTS, SSH_FX_NO_CONNECTION, SSH_FX_NO_SUCH_FILE,
    SSH_FX_NO_SUCH_PATH, SSH_FX_OP_UNSUPPORTED, SSH_FX_PERMISSION_DENIED, SSH_FX_WRITE_PROTECT,
    SftpAttributes, SftpClient, SftpError, SftpHandle, SftpOpenFlags, SftpReadDirResult,
    SftpReadResult,
};

use crate::ssh::client::{
    ActiveConnection, DeadlineTcpStream, is_timeout, map_session_error, open_session,
    return_credit, set_deadline,
};
use crate::ssh::error::SshError;
use crate::ssh::types::{
    HARD_MAX_SFTP_BYTES, MAX_SFTP_DIR_ENTRIES, MAX_SFTP_PATH_BYTES, SftpDirEntry, SftpStat,
    SftpTransferOptions, SftpTransferResult,
};

/// Chunk size for SFTP reads and writes. 64 KiB matches what OpenSSH
/// `sftp-server` accepts and doubles throughput versus a 32 KiB window of one
/// in-flight request. The pinned `SftpClient::read` exchanges one request at a
/// time, so a multi-request pipeline is not available on this API.
const SFTP_CHUNK_SIZE: usize = 64 * 1024;

/// Cumulative `name + long_name` byte budget for one directory listing.
const MAX_SFTP_DIR_BYTES: usize = 16 * 1024 * 1024;
const TEMP_FILE_ATTEMPTS: usize = 64;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

enum OpError {
    NonFatal(SshError),
    Fatal(SshError),
}

impl OpError {
    fn into_error(self) -> SshError {
        match self {
            Self::NonFatal(err) | Self::Fatal(err) => err,
        }
    }
}

// A failed cleanup prevents reuse but must not hide why the operation failed.
fn after_cleanup<R>(
    result: Result<R, OpError>,
    cleanup: Result<(), SshError>,
) -> Result<R, OpError> {
    match cleanup {
        Ok(()) => result,
        Err(cleanup) => Err(OpError::Fatal(
            result.err().map_or(cleanup, OpError::into_error),
        )),
    }
}

struct TempFileGuard {
    /// Pinned parent directory. Cleanup uses `unlinkat` so a swapped path
    /// cannot redirect the delete.
    #[cfg(unix)]
    parent: Option<File>,
    #[cfg(unix)]
    name: Option<std::ffi::OsString>,
    path: Option<PathBuf>,
}

impl TempFileGuard {
    #[cfg(not(unix))]
    fn path_only(path: PathBuf) -> Self {
        Self {
            #[cfg(unix)]
            parent: None,
            #[cfg(unix)]
            name: None,
            path: Some(path),
        }
    }

    #[cfg(unix)]
    fn anchored(parent: File, name: std::ffi::OsString) -> Self {
        Self {
            parent: Some(parent),
            name: Some(name),
            path: None,
        }
    }

    #[cfg(unix)]
    fn name(&self) -> Option<&std::ffi::OsStr> {
        self.name.as_deref()
    }

    #[cfg(not(unix))]
    fn path(&self) -> &Path {
        self.path
            .as_deref()
            .expect("temp file path accessed before disarm")
    }

    fn disarm(&mut self) {
        #[cfg(unix)]
        {
            self.parent = None;
            self.name = None;
        }
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let (Some(parent), Some(name)) = (self.parent.as_ref(), self.name.as_deref()) {
            let _ = rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::empty());
            return;
        }
        if let Some(ref path) = self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Inactivity budget plus an absolute ceiling that is never restarted.
#[derive(Clone, Copy)]
pub(crate) struct SftpBudget {
    /// Re-armed on stream progress. Does not extend [`Self::hard_deadline`].
    pub(crate) inactivity: Duration,
    /// Absolute outer deadline captured from enqueue time.
    pub(crate) hard_deadline: Instant,
}

impl SftpBudget {
    fn expired(self) -> bool {
        Instant::now() >= self.hard_deadline
    }

    fn next_deadline(self) -> Instant {
        Instant::now()
            .checked_add(self.inactivity)
            .unwrap_or(self.hard_deadline)
            .min(self.hard_deadline)
    }
}

/// Shared clock reset before each SFTP operation on a cached channel.
pub(crate) struct SftpOpClock {
    pub(crate) inactivity: Duration,
    pub(crate) deadline: Instant,
    pub(crate) fatal_error: Option<SshError>,
}

/// Byte-stream adapter bridging one SSH `"sftp"` subsystem session channel to
/// `neotales_ssh::sftp::SftpClient`.
///
/// The stream owns the session table so a cached [`SftpClient`] can outlive a
/// single call. Each I/O locks the table only for that call.
pub(crate) struct SftpChannelStream {
    sessions: Arc<Mutex<crate::ssh::client::SshSessions>>,
    clock: Arc<Mutex<SftpOpClock>>,
    deadline_cell: Arc<Mutex<Option<Instant>>>,
    session: u32,
    inactivity: Duration,
    hard_deadline: Instant,
    deadline: Instant,
    incoming: VecDeque<u8>,
    peer_eof: bool,
    peer_closed: bool,
    fatal_error: Option<SshError>,
}

/// Cached SFTP client reused across consecutive SFTP calls on one connection.
pub(crate) struct CachedSftp {
    pub(crate) client: SftpClient<SftpChannelStream>,
}

impl SftpChannelStream {
    fn new(
        sessions: Arc<Mutex<crate::ssh::client::SshSessions>>,
        deadline_cell: Arc<Mutex<Option<Instant>>>,
        session: u32,
        budget: SftpBudget,
    ) -> Self {
        let deadline = budget.next_deadline();
        Self {
            sessions,
            clock: Arc::new(Mutex::new(SftpOpClock {
                inactivity: budget.inactivity,
                deadline,
                fatal_error: None,
            })),
            deadline_cell,
            session,
            inactivity: budget.inactivity,
            hard_deadline: budget.hard_deadline,
            deadline,
            incoming: VecDeque::new(),
            peer_eof: false,
            peer_closed: false,
            fatal_error: None,
        }
    }

    /// Arms inactivity without extending the absolute hard deadline.
    pub(crate) fn arm(&mut self, budget: SftpBudget) {
        self.inactivity = budget.inactivity;
        self.hard_deadline = budget.hard_deadline;
        self.deadline = budget.next_deadline();
        self.fatal_error = None;
        if let Ok(mut clock) = self.clock.lock() {
            clock.inactivity = self.inactivity;
            clock.deadline = self.deadline;
            clock.fatal_error = None;
        }
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, crate::ssh::client::SshSessions> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn take_fatal_error(&mut self) -> Option<SshError> {
        self.fatal_error.take()
    }

    /// Re-arm inactivity after progress, never past the hard deadline.
    fn touch(&mut self) {
        let next = Instant::now()
            .checked_add(self.inactivity)
            .unwrap_or(self.hard_deadline);
        self.deadline = next.min(self.hard_deadline);
    }

    fn fail(&mut self, error: SshError) -> io::Error {
        let kind = if matches!(error, SshError::Timeout) {
            io::ErrorKind::TimedOut
        } else {
            io::ErrorKind::Other
        };
        if self.fatal_error.is_none() {
            self.fatal_error = Some(error);
        }
        io::Error::new(kind, "SFTP channel transport error")
    }

    fn dispatch_one(&mut self) -> io::Result<()> {
        if let Err(err) = set_deadline(&self.deadline_cell, self.deadline) {
            return Err(self.fail(err));
        }
        let event = {
            let mut sessions = self.sessions();
            sessions.dispatch_one()
        };
        let event = match event {
            Ok(event) => event,
            Err(err) => {
                let mapped = map_session_error(err, self.deadline);
                return Err(self.fail(mapped));
            }
        };
        match event {
            SessionEvent::Data { session, data } if session == self.session => {
                self.touch();
                self.incoming.extend(data);
            }
            SessionEvent::ExtendedData { session, data, .. } if session == self.session => {
                let credit = {
                    let session_id = self.session;
                    let deadline = self.deadline;
                    let mut sessions = self.sessions();
                    return_credit(&mut sessions, session_id, data.len(), deadline)
                };
                if let Err(err) = credit {
                    return Err(self.fail(err));
                }
            }
            SessionEvent::WindowAdjusted { session, .. } if session == self.session => {}
            SessionEvent::ExitStatus { session, .. } if session == self.session => {}
            SessionEvent::Eof { session } if session == self.session => {
                self.peer_eof = true;
            }
            SessionEvent::Close { session } if session == self.session => {
                self.peer_eof = true;
                self.peer_closed = true;
            }
            _ => {
                return Err(self.fail(SshError::Session));
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<(), SshError> {
        if let Some(err) = self.fatal_error.take() {
            return Err(err);
        }
        // Teardown must not inherit an already-expired operation clock.
        self.deadline = Instant::now() + Duration::from_secs(2);
        set_deadline(&self.deadline_cell, self.deadline)?;
        self.sessions()
            .send_close(self.session)
            .map_err(|err| map_session_error(err, self.deadline))?;
        if self.peer_closed {
            return Ok(());
        }
        loop {
            set_deadline(&self.deadline_cell, self.deadline)?;
            let event = {
                let mut sessions = self.sessions();
                sessions
                    .dispatch_one()
                    .map_err(|err| map_session_error(err, self.deadline))?
            };
            match event {
                SessionEvent::Close { session } if session == self.session => return Ok(()),
                SessionEvent::Data { session, data }
                | SessionEvent::ExtendedData { session, data, .. }
                    if session == self.session =>
                {
                    let mut sessions = self.sessions();
                    return_credit(&mut sessions, self.session, data.len(), self.deadline)?;
                }
                SessionEvent::ExitStatus { session, .. }
                | SessionEvent::Eof { session }
                | SessionEvent::WindowAdjusted { session, .. }
                    if session == self.session => {}
                _ => return Err(SshError::Session),
            }
        }
    }
}

impl Read for SftpChannelStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.incoming.is_empty() {
            if self.peer_eof {
                return Ok(0);
            }
            self.dispatch_one()?;
        }
        let count = buf.len().min(self.incoming.len());
        let (front, back) = self.incoming.as_slices();
        if front.len() >= count {
            buf[..count].copy_from_slice(&front[..count]);
        } else {
            let tail = count - front.len();
            buf[..front.len()].copy_from_slice(front);
            buf[front.len()..count].copy_from_slice(&back[..tail]);
        }
        self.incoming.drain(..count);
        if !self.peer_eof && !self.peer_closed {
            if let Err(err) = set_deadline(&self.deadline_cell, self.deadline) {
                return Err(self.fail(err));
            }
            let credit = {
                let session_id = self.session;
                let deadline = self.deadline;
                let mut sessions = self.sessions();
                return_credit(&mut sessions, session_id, count, deadline)
            };
            if let Err(err) = credit {
                return Err(self.fail(err));
            }
        }
        Ok(count)
    }
}

impl Write for SftpChannelStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let (window, packet) = {
                let session_id = self.session;
                let sessions = self.sessions();
                if let Some(state) = sessions.connection().channel(session_id) {
                    (
                        Some(state.remote_window()),
                        Some(state.remote_maximum_packet_size()),
                    )
                } else {
                    (None, None)
                }
            };
            let (Some(window), Some(packet)) = (window, packet) else {
                return Err(self.fail(SshError::Session));
            };
            let count = buf
                .len()
                .min(window as usize)
                .min(packet as usize)
                .min(MAX_CHANNEL_DATA_SIZE);
            if count > 0 {
                if let Err(err) = set_deadline(&self.deadline_cell, self.deadline) {
                    return Err(self.fail(err));
                }
                self.touch();
                let deadline = self.deadline;
                let session_id = self.session;
                let send = self.sessions().send_data(session_id, &buf[..count]);
                return send.map_err(|err| {
                    let mapped = map_session_error(err, deadline);
                    self.fail(mapped)
                });
            }
            if self.peer_eof || self.peer_closed || packet == 0 {
                return Err(self.fail(SshError::Session));
            }
            self.dispatch_one()?;
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn validate_remote_path(remote_path: &str) -> Result<(), SshError> {
    if remote_path.is_empty()
        || remote_path.len() > MAX_SFTP_PATH_BYTES
        || remote_path.as_bytes().contains(&0)
    {
        return Err(SshError::argument(
            "remotePath must be a non-empty path of at most 4096 bytes without NUL bytes",
        ));
    }
    Ok(())
}

pub(crate) fn validate_transfer_options(options: &SftpTransferOptions) -> Result<(), SshError> {
    if options.max_bytes == 0 {
        return Err(SshError::argument("maxBytes must be at least 1"));
    }
    if options.max_bytes > HARD_MAX_SFTP_BYTES {
        return Err(SshError::limit(
            "maxBytes exceeds the maximum SFTP transfer limit",
        ));
    }
    if options.mode.is_some_and(|mode| mode > 0o7777) {
        return Err(SshError::argument(
            "mode must be a permission mask of at most 0o7777",
        ));
    }
    Ok(())
}

fn parent_changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "local parent path changed before rename",
    )
}

fn copy_exclusive_from_open(tmp_file: &mut File, dest: &mut File) -> io::Result<()> {
    tmp_file.seek(SeekFrom::Start(0))?;
    io::copy(tmp_file, dest)?;
    dest.sync_all()?;
    Ok(())
}

fn validate_memory_limit(max_bytes: u64) -> Result<(), SshError> {
    if max_bytes == 0 {
        return Err(SshError::argument("maxBytes must be at least 1"));
    }
    if max_bytes > super::MAX_TRANSFER_BYTES {
        return Err(SshError::limit("maxBytes exceeds the in-memory SFTP limit"));
    }
    Ok(())
}

fn sftp_stat_from_attrs(attrs: &SftpAttributes) -> SftpStat {
    const S_IFMT: u32 = 0o170_000;
    const S_IFREG: u32 = 0o100_000;
    const S_IFDIR: u32 = 0o040_000;
    const S_IFLNK: u32 = 0o120_000;

    let file_type = attrs.permissions.map(|perm| perm & S_IFMT);
    SftpStat {
        size: attrs.size.unwrap_or(0),
        is_file: file_type == Some(S_IFREG),
        is_dir: file_type == Some(S_IFDIR),
        is_symlink: file_type == Some(S_IFLNK),
        permissions: attrs.permissions,
        uid: attrs.uid,
        gid: attrs.gid,
        atime: attrs.access_time,
        mtime: attrs.modify_time,
    }
}

fn map_sftp_status(code: u32) -> SshError {
    match code {
        SSH_FX_NO_SUCH_FILE => SshError::sftp("SFTP remote file or directory does not exist"),
        SSH_FX_PERMISSION_DENIED => SshError::sftp("SFTP permission denied"),
        SSH_FX_NO_SUCH_PATH => SshError::sftp("SFTP remote path does not exist"),
        SSH_FX_FILE_ALREADY_EXISTS => SshError::sftp("SFTP remote file already exists"),
        SSH_FX_WRITE_PROTECT => SshError::sftp("SFTP remote filesystem is write-protected"),
        SSH_FX_OP_UNSUPPORTED => SshError::sftp("SFTP operation is unsupported by the server"),
        SSH_FX_NO_CONNECTION | SSH_FX_CONNECTION_LOST => {
            SshError::sftp("SFTP server lost backend connection")
        }
        _ => SshError::sftp("SFTP server rejected the operation"),
    }
}

/// Map an SFTP version-handshake failure onto the caller's timeout or session code.
///
/// A silent or stalled subsystem never produces a VERSION packet. The stream
/// reports that as a timed-out read once `sftpTimeoutMs` elapses; other handshake
/// failures stay fatal session errors. Either way the caller drops the connection.
fn map_sftp_connect_error(error: SftpError, deadline: Instant) -> SshError {
    match error {
        SftpError::Io(io_err) if is_timeout(&io_err) || Instant::now() >= deadline => {
            SshError::Timeout
        }
        SftpError::Io(io_err) => SshError::io(io_err),
        _ if Instant::now() >= deadline => SshError::Timeout,
        _ => SshError::Session,
    }
}

fn classify_sftp_error(error: SftpError, stream: &mut SftpChannelStream) -> OpError {
    match error {
        SftpError::Status(code) => OpError::NonFatal(map_sftp_status(code)),
        SftpError::Io(io_err) => {
            if let Some(fatal) = stream.take_fatal_error() {
                OpError::Fatal(fatal)
            } else if is_timeout(&io_err) || Instant::now() >= stream.deadline {
                OpError::Fatal(SshError::Timeout)
            } else {
                OpError::Fatal(SshError::io(io_err))
            }
        }
        SftpError::InvalidPath | SftpError::PathTooLong => {
            OpError::NonFatal(SshError::default_argument())
        }
        _ => OpError::Fatal(SshError::Session),
    }
}

fn close_remote_handle<R>(
    sftp: &mut SftpClient<SftpChannelStream>,
    handle: SftpHandle,
    result: Result<R, OpError>,
) -> Result<R, OpError> {
    if matches!(result, Err(OpError::Fatal(_))) {
        return result;
    }
    // Even a valid failure status doesn't confirm handle release.
    let cleanup = sftp
        .close(handle)
        .map_err(|err| classify_sftp_error(err, sftp.transport_mut()).into_error());
    after_cleanup(result, cleanup)
}

fn open_sftp_channel(
    sessions: &mut ClientSessions<ClientTransport<DeadlineTcpStream>>,
    deadline_cell: &Arc<Mutex<Option<Instant>>>,
    deadline: Instant,
) -> Result<u32, SshError> {
    let session = open_session(sessions, deadline_cell, deadline)?;
    set_deadline(deadline_cell, deadline)?;
    sessions
        .request_sftp(session, true)
        .map_err(|err| map_session_error(err, deadline))?;
    loop {
        set_deadline(deadline_cell, deadline)?;
        match sessions
            .dispatch_one()
            .map_err(|err| map_session_error(err, deadline))?
        {
            SessionEvent::RequestSucceeded { session: id } if id == session => return Ok(session),
            SessionEvent::WindowAdjusted { session: id, .. } if id == session => {}
            SessionEvent::RequestFailed { .. } | SessionEvent::OpenRejected { .. } => {
                return Err(SshError::Session);
            }
            _ => return Err(SshError::Session),
        }
    }
}

fn expire_cached_sftp(active_slot: &mut Option<ActiveConnection>) -> Result<(), SshError> {
    let Some(active) = active_slot.as_mut() else {
        return Err(SshError::Closed);
    };
    if let Err(err) = clear_cached_sftp(active) {
        active_slot.take();
        return Err(err);
    }
    Ok(())
}

fn run_sftp_session<R, F>(
    active_slot: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    op: F,
) -> Result<R, SshError>
where
    F: FnOnce(&mut SftpClient<SftpChannelStream>) -> Result<R, OpError>,
{
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    if budget.expired() {
        expire_cached_sftp(active_slot)?;
        return Err(SshError::Timeout);
    }
    let Some(active) = active_slot.as_mut() else {
        return Err(SshError::Closed);
    };
    // Socket reads observe the absolute deadline, not a restarted duration.
    set_deadline(&active.deadline, budget.hard_deadline)?;
    if active.cached_sftp.is_none() {
        let deadline = budget.hard_deadline;
        let opened = {
            let mut sessions = active
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            open_sftp_channel(&mut sessions, &active.deadline, deadline)
        };
        let session = match opened {
            Ok(session) => session,
            Err(err) => {
                active_slot.take();
                return Err(err);
            }
        };
        let stream = SftpChannelStream::new(
            Arc::clone(&active.sessions),
            Arc::clone(&active.deadline),
            session,
            budget,
        );
        match SftpClient::connect(stream) {
            Ok(client) => {
                active.sftp_channel_opens = active.sftp_channel_opens.saturating_add(1);
                active.cached_sftp = Some(CachedSftp { client });
            }
            Err(err) => {
                // `SftpClient::connect` consumes the stream, so a handshake that
                // stalls until the hard deadline arrives as an I/O error rather
                // than the stream's stored `SshError::Timeout`. Preserve that
                // deadline as `VAEL_SSH_TIMEOUT` and still drop the socket.
                let mapped = map_sftp_connect_error(err, deadline);
                active_slot.take();
                return Err(mapped);
            }
        }
    }
    let client = &mut active_slot
        .as_mut()
        .expect("active")
        .cached_sftp
        .as_mut()
        .expect("cached sftp")
        .client;
    client.transport_mut().arm(budget);
    match op(client) {
        Ok(value) => Ok(value),
        Err(OpError::NonFatal(err)) => Err(err),
        Err(OpError::Fatal(err)) => {
            active_slot.take();
            Err(err)
        }
    }
}

pub(crate) fn clear_cached_sftp(active: &mut ActiveConnection) -> Result<(), SshError> {
    if let Some(cached) = active.cached_sftp.take() {
        cached.client.into_inner().finish()?;
    }
    Ok(())
}

pub(crate) fn stat(
    active_slot: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    remote_path: &str,
) -> Result<SftpStat, SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;

    run_sftp_session(active_slot, budget, |sftp| {
        let attrs = sftp
            .stat(remote_path)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
        Ok(sftp_stat_from_attrs(&attrs))
    })
}

/// Require an acknowledged close, but keep the primary error if cleanup fails.
fn with_remote_handle<R>(
    sftp: &mut SftpClient<SftpChannelStream>,
    path: &str,
    flags: SftpOpenFlags,
    attrs: &SftpAttributes,
    op: impl FnOnce(&mut SftpClient<SftpChannelStream>, &SftpHandle) -> Result<R, OpError>,
) -> Result<R, OpError> {
    let handle = sftp
        .open_with_attributes(path, flags, attrs)
        .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
    let result = op(sftp, &handle);
    close_remote_handle(sftp, handle, result)
}

fn empty_read_error() -> OpError {
    OpError::NonFatal(SshError::sftp("SFTP read made no progress without EOF"))
}

pub(crate) fn read_file(
    active: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    path: &str,
    max_bytes: u64,
    follow_symlinks: bool,
) -> Result<Vec<u8>, SshError> {
    if active.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(path)?;
    validate_memory_limit(max_bytes)?;
    run_sftp_session(active, budget, |sftp| {
        // SFTP v3 has no O_NOFOLLOW. When the caller does not follow links,
        // lstat is an advisory refusal against well-behaved servers.
        if !follow_symlinks {
            let lstat_attrs = sftp
                .lstat(path)
                .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
            if sftp_stat_from_attrs(&lstat_attrs).is_symlink {
                return Err(OpError::NonFatal(SshError::sftp(
                    "remote path is a symbolic link",
                )));
            }
        }
        with_remote_handle(
            sftp,
            path,
            SftpOpenFlags::READ,
            &SftpAttributes::new(),
            |sftp, handle| {
                let limit = || OpError::NonFatal(SshError::limit("remote file exceeds maxBytes"));
                let mut bytes = Vec::new();
                loop {
                    // Probe one byte beyond the budget to distinguish exact size
                    // from overflow, even if remote size metadata is stale.
                    let remaining = max_bytes - bytes.len() as u64;
                    let request = (remaining + 1).min(SFTP_CHUNK_SIZE as u64) as u32;
                    let reply = sftp
                        .read(handle, bytes.len() as u64, request)
                        .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
                    let chunk = match reply {
                        SftpReadResult::Eof => return Ok(bytes),
                        SftpReadResult::Data(chunk) => chunk,
                    };
                    if chunk.is_empty() {
                        return Err(empty_read_error());
                    }
                    if chunk.len() as u64 > remaining {
                        return Err(limit());
                    }
                    let required = bytes.len() + chunk.len();
                    if required > bytes.capacity() {
                        let target = required.max(bytes.capacity() * 2).min(max_bytes as usize);
                        bytes
                            .try_reserve_exact(target - bytes.len())
                            .map_err(|_| OpError::NonFatal(SshError::default_limit()))?;
                    }
                    bytes.extend_from_slice(&chunk);
                }
            },
        )
    })
}

pub(crate) fn write_file(
    active: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    path: &str,
    bytes: &[u8],
    opts: &super::SftpWriteOptions,
) -> Result<(), SshError> {
    if active.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(path)?;
    validate_memory_limit(opts.max_bytes)?;
    if bytes.len() as u64 > opts.max_bytes {
        return Err(SshError::limit("data exceeds maxBytes"));
    }
    if opts.mode.is_some_and(|mode| mode > 0o7777) {
        return Err(SshError::argument("mode exceeds the POSIX permission bits"));
    }
    let flags = SftpOpenFlags::WRITE
        | SftpOpenFlags::CREAT
        | if opts.overwrite {
            SftpOpenFlags::TRUNC
        } else {
            SftpOpenFlags::EXCL
        };
    let attrs = SftpAttributes::new().with_permissions(opts.mode);
    run_sftp_session(active, budget, |sftp| {
        with_remote_handle(sftp, path, flags, &attrs, |sftp, handle| {
            let mut offset = 0;
            for chunk in bytes.chunks(SFTP_CHUNK_SIZE) {
                sftp.write(handle, offset, chunk)
                    .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
                offset += chunk.len() as u64;
            }
            Ok(())
        })
    })
}

pub(crate) fn read_dir(
    active_slot: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    remote_path: &str,
    max_entries: Option<usize>,
) -> Result<Vec<SftpDirEntry>, SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;
    let cap = max_entries
        .unwrap_or(MAX_SFTP_DIR_ENTRIES)
        .min(MAX_SFTP_DIR_ENTRIES);

    run_sftp_session(active_slot, budget, |sftp| {
        let handle = sftp
            .opendir(remote_path)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
        let mut entries = Vec::new();
        let mut listed_bytes = 0usize;
        loop {
            match sftp.readdir_result(&handle) {
                Ok(SftpReadDirResult::Eof) => break,
                Ok(SftpReadDirResult::Entries(batch)) => {
                    for entry in batch {
                        // Charge raw bytes before decoding or skipping "." / ".."
                        // so a peer cannot burn the worker on skipped entries.
                        let added = entry.name.len().saturating_add(entry.long_name.len());
                        if listed_bytes.saturating_add(added) > MAX_SFTP_DIR_BYTES {
                            let err =
                                SshError::limit("SFTP directory listing exceeded the byte budget");
                            return close_remote_handle(sftp, handle, Err(OpError::NonFatal(err)));
                        }
                        listed_bytes = listed_bytes.saturating_add(added);
                        let name = match std::str::from_utf8(&entry.name) {
                            Ok(name) => name,
                            Err(_) => {
                                let err = SshError::argument(
                                    "SFTP directory entry name is not valid UTF-8",
                                );
                                return close_remote_handle(
                                    sftp,
                                    handle,
                                    Err(OpError::NonFatal(err)),
                                );
                            }
                        };
                        if name == "." || name == ".." {
                            continue;
                        }
                        let long_name = match std::str::from_utf8(&entry.long_name) {
                            Ok(long_name) => long_name.to_owned(),
                            Err(_) => {
                                let err = SshError::sftp(
                                    "SFTP directory entry long name is not valid UTF-8",
                                );
                                return close_remote_handle(
                                    sftp,
                                    handle,
                                    Err(OpError::NonFatal(err)),
                                );
                            }
                        };
                        if entries.len() >= cap {
                            let err =
                                SshError::limit("SFTP directory listing exceeded entry limit");
                            return close_remote_handle(sftp, handle, Err(OpError::NonFatal(err)));
                        }
                        entries.push(SftpDirEntry {
                            name: name.to_owned(),
                            long_name,
                            stat: sftp_stat_from_attrs(&entry.attributes),
                        });
                    }
                }
                Err(err) => {
                    let mapped = classify_sftp_error(err, sftp.transport_mut());
                    return close_remote_handle(sftp, handle, Err(mapped));
                }
            }
        }
        close_remote_handle(sftp, handle, Ok(entries))
    })
}

pub(crate) fn mkdir(
    active_slot: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    remote_path: &str,
    mode: Option<u32>,
) -> Result<(), SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;

    run_sftp_session(active_slot, budget, |sftp| {
        let res = match mode {
            Some(perm) => {
                if perm > 0o7777 {
                    return Err(OpError::NonFatal(SshError::argument(
                        "mode must be a permission mask of at most 0o7777",
                    )));
                }
                let attrs = SftpAttributes::new().with_permissions(Some(perm));
                sftp.mkdir(remote_path, &attrs)
            }
            None => sftp.mkdir_default(remote_path),
        };
        res.map_err(|err| classify_sftp_error(err, sftp.transport_mut()))
    })
}

pub(crate) fn remove(
    active_slot: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    remote_path: &str,
) -> Result<(), SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;

    run_sftp_session(active_slot, budget, |sftp| {
        sftp.remove(remote_path)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))
    })
}

pub(crate) fn rmdir(
    active_slot: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    remote_path: &str,
) -> Result<(), SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;

    run_sftp_session(active_slot, budget, |sftp| {
        sftp.rmdir(remote_path)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))
    })
}

fn open_local_upload_file(
    local_path: &Path,
    follow_symlinks: bool,
) -> Result<(File, u64), SshError> {
    let lmeta = std::fs::symlink_metadata(local_path).map_err(SshError::io)?;
    if !follow_symlinks && lmeta.file_type().is_symlink() {
        return Err(SshError::io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local path must not be a symbolic link",
        )));
    }
    // Reject FIFO, socket, and device nodes before `open`, which would block
    // forever on a reader-less FIFO and is outside every SFTP deadline.
    if !lmeta.file_type().is_file() && !(follow_symlinks && lmeta.file_type().is_symlink()) {
        return Err(SshError::io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local path must refer to a regular file",
        )));
    }
    let file = open_upload_source(local_path, follow_symlinks, &lmeta)?;
    let fmeta = file.metadata().map_err(SshError::io)?;
    if !fmeta.is_file() {
        return Err(SshError::io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local path must refer to a regular file",
        )));
    }
    Ok((file, fmeta.len()))
}

fn open_upload_source(
    local_path: &Path,
    follow_symlinks: bool,
    lmeta: &std::fs::Metadata,
) -> Result<File, SshError> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, fcntl_getfl, fcntl_setfl, open};
        use std::os::unix::fs::MetadataExt as _;
        let expected = if follow_symlinks {
            std::fs::metadata(local_path).map_err(SshError::io)?
        } else {
            lmeta.clone()
        };
        let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
        if !follow_symlinks {
            flags |= OFlags::NOFOLLOW;
        }
        let file = File::from(
            open(local_path, flags, Mode::empty()).map_err(|err| SshError::io(err.into()))?,
        );
        let fmeta = file.metadata().map_err(SshError::io)?;
        if !fmeta.is_file() {
            return Err(SshError::io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local path must refer to a regular file",
            )));
        }
        if (expected.dev(), expected.ino()) != (fmeta.dev(), fmeta.ino()) {
            return Err(SshError::io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local path changed while opening",
            )));
        }
        let current = fcntl_getfl(&file).map_err(|err| SshError::io(err.into()))?;
        fcntl_setfl(&file, current.difference(OFlags::NONBLOCK))
            .map_err(|err| SshError::io(err.into()))?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let _ = (follow_symlinks, lmeta);
        let mut opts = OpenOptions::new();
        opts.read(true);
        #[cfg(windows)]
        if !follow_symlinks {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = opts.open(local_path).map_err(SshError::io)?;
        let fmeta = file.metadata().map_err(SshError::io)?;
        if !fmeta.is_file() {
            return Err(SshError::io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local path must refer to a regular file",
            )));
        }
        Ok(file)
    }
}

pub(crate) fn upload(
    active_slot: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    local_path: &Path,
    remote_path: &str,
    options: &SftpTransferOptions,
) -> Result<SftpTransferResult, SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;
    validate_transfer_options(options)?;

    let (file, file_len) = open_local_upload_file(local_path, options.follow_symlinks)?;
    if file_len > options.max_bytes {
        return Err(SshError::limit(
            "local file exceeds maxBytes transfer limit",
        ));
    }

    let mut flags = SftpOpenFlags::WRITE | SftpOpenFlags::CREAT;
    if options.overwrite {
        flags |= SftpOpenFlags::TRUNC;
    } else {
        flags |= SftpOpenFlags::EXCL;
    }
    let open_attrs = options
        .mode
        .map(|perm| SftpAttributes::new().with_permissions(Some(perm)))
        .unwrap_or_default();

    run_sftp_session(active_slot, budget, |sftp| {
        let handle = sftp
            .open_with_attributes(remote_path, flags, &open_attrs)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;

        let mut reader = file.take(options.max_bytes.saturating_add(1));
        let mut buf = vec![0_u8; SFTP_CHUNK_SIZE];
        let mut offset: u64 = 0;

        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    return close_remote_handle(
                        sftp,
                        handle,
                        Err(OpError::NonFatal(SshError::io(err))),
                    );
                }
            };
            let Some(new_offset) = offset
                .checked_add(n as u64)
                .filter(|&end| end <= options.max_bytes)
            else {
                let err = SshError::limit("local file exceeds maxBytes transfer limit");
                return close_remote_handle(sftp, handle, Err(OpError::NonFatal(err)));
            };
            if let Err(err) = sftp.write(&handle, offset, &buf[..n]) {
                let mapped = classify_sftp_error(err, sftp.transport_mut());
                return close_remote_handle(sftp, handle, Err(mapped));
            }
            offset = new_offset;
        }

        close_remote_handle(sftp, handle, Ok(()))?;
        if let Some(perm) = options.mode {
            let attrs = SftpAttributes::new().with_permissions(Some(perm & 0o7777));
            sftp.setstat(remote_path, &attrs)
                .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
        }
        Ok(SftpTransferResult {
            bytes_transferred: offset,
        })
    })
}

fn validate_local_download_target(
    local_path: &Path,
    overwrite: bool,
    follow_symlinks: bool,
) -> Result<AnchoredParent, SshError> {
    if local_path.file_name().is_none() {
        return Err(SshError::argument("localPath must include a file name"));
    }
    let parent = match local_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent_meta = std::fs::symlink_metadata(parent).map_err(SshError::io)?;
    if parent_meta.file_type().is_symlink() {
        return Err(SshError::io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local parent path must not be a symbolic link",
        )));
    }
    if !parent_meta.is_dir() {
        return Err(SshError::io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local parent path is not a directory",
        )));
    }
    match std::fs::symlink_metadata(local_path) {
        Ok(meta) => {
            if meta.file_type().is_dir() || (!follow_symlinks && meta.file_type().is_symlink()) {
                return Err(SshError::io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "local destination cannot be a directory or symbolic link",
                )));
            }
            if !overwrite {
                return Err(SshError::io(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "local destination already exists",
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(SshError::io(err)),
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        if parent_meta.file_attributes() & 0x0000_0400 != 0 {
            return Err(SshError::io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local parent path must not be a reparse point",
            )));
        }
    }
    let dest_name = local_path
        .file_name()
        .ok_or_else(|| SshError::argument("localPath must include a file name"))?
        .to_os_string();
    anchor_download_parent(parent, dest_name)
}

#[cfg(unix)]
type ParentIdentity = (u64, u64);
#[cfg(windows)]
type ParentIdentity = (u64, [u8; 16]);
#[cfg(not(any(unix, windows)))]
type ParentIdentity = ();

struct AnchoredParent {
    #[cfg_attr(not(unix), allow(dead_code))]
    dest_name: std::ffi::OsString,
    #[cfg(any(unix, windows))]
    dir: File,
    #[cfg(not(unix))]
    path: PathBuf,
    identity: ParentIdentity,
}

fn anchor_download_parent(
    parent: &Path,
    dest_name: std::ffi::OsString,
) -> Result<AnchoredParent, SshError> {
    #[cfg(unix)]
    {
        use rustix::fs::{FileType, Mode, OFlags, fstat, open};
        use std::os::fd::AsFd as _;
        let dir = File::from(
            open(
                parent,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|err| SshError::io(err.into()))?,
        );
        let st = fstat(dir.as_fd()).map_err(|err| SshError::io(err.into()))?;
        if FileType::from_raw_mode(st.st_mode) != FileType::Directory {
            return Err(SshError::io(parent_changed()));
        }
        Ok(AnchoredParent {
            dest_name,
            identity: (st.st_dev as u64, st.st_ino as u64),
            dir,
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent)
            .map_err(SshError::io)?;
        let meta = dir.metadata().map_err(SshError::io)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !meta.is_dir() {
            return Err(SshError::io(parent_changed()));
        }
        let identity = crate::sftp_windows::windows_file_identity(&dir).map_err(SshError::io)?;
        Ok(AnchoredParent {
            dest_name,
            dir,
            path: parent.to_path_buf(),
            identity,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = parent;
        Ok(AnchoredParent {
            dest_name,
            path: parent.to_path_buf(),
            identity: (),
        })
    }
}

fn confirm_anchor(anchor: &AnchoredParent) -> Result<(), SshError> {
    #[cfg(unix)]
    {
        use rustix::fs::{FileType, fstat};
        use std::os::fd::AsFd as _;
        let st = fstat(anchor.dir.as_fd()).map_err(|err| SshError::io(err.into()))?;
        if FileType::from_raw_mode(st.st_mode) != FileType::Directory
            || (st.st_dev as u64, st.st_ino as u64) != anchor.identity
        {
            return Err(SshError::io(parent_changed()));
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        // The held handle's identity is stable across creation of our own
        // sibling temp file inside the parent (unlike `last_write_time`),
        // and re-opening `anchor.path` catches a genuine directory swap.
        let held_meta = anchor.dir.metadata().map_err(SshError::io)?;
        if held_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !held_meta.is_dir() {
            return Err(SshError::io(parent_changed()));
        }
        if crate::sftp_windows::windows_file_identity(&anchor.dir).map_err(SshError::io)?
            != anchor.identity
        {
            return Err(SshError::io(parent_changed()));
        }
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&anchor.path)
            .map_err(SshError::io)?;
        let meta = dir.metadata().map_err(SshError::io)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !meta.is_dir() {
            return Err(SshError::io(parent_changed()));
        }
        if crate::sftp_windows::windows_file_identity(&dir).map_err(SshError::io)?
            != anchor.identity
        {
            return Err(SshError::io(parent_changed()));
        }
        return Ok(());
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = anchor;
        Ok(())
    }
}

fn temp_name() -> std::ffi::OsString {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::ffi::OsString::from(format!(".vael-sftp-{pid}-{nanos:x}-{seq}.tmp"))
}

fn create_sibling_temp_file(anchor: &AnchoredParent) -> io::Result<(File, TempFileGuard)> {
    for _ in 0..TEMP_FILE_ATTEMPTS {
        let name = temp_name();
        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags, openat};
            use std::os::fd::AsFd as _;
            let parent = anchor.dir.try_clone()?;
            match openat(
                anchor.dir.as_fd(),
                name.as_os_str(),
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(fd) => {
                    return Ok((File::from(fd), TempFileGuard::anchored(parent, name)));
                }
                Err(err) if err == rustix::io::Errno::EXIST => continue,
                Err(err) => return Err(err.into()),
            }
        }
        #[cfg(not(unix))]
        {
            confirm_anchor(anchor).map_err(|err| io::Error::other(err.to_string()))?;
            let candidate = anchor.path.join(&name);
            let mut opts = OpenOptions::new();
            opts.read(true).write(true).create_new(true);
            match opts.open(&candidate) {
                Ok(file) => {
                    // Arm deletion before the anchor check so a failed check
                    // unlinks the file `create_new` just created.
                    let guard = TempFileGuard::path_only(candidate);
                    confirm_anchor(anchor).map_err(|err| io::Error::other(err.to_string()))?;
                    return Ok((file, guard));
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "unable to allocate unique temporary download file",
    ))
}

#[derive(Clone, Copy)]
struct PublishGate<'a> {
    deadline: Instant,
    cancelled: &'a AtomicBool,
}

fn publish_still_allowed(gate: PublishGate<'_>) -> io::Result<()> {
    if gate.cancelled.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "ssh download cancelled before publish",
        ));
    }
    if Instant::now() >= gate.deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "ssh download deadline expired before publish",
        ));
    }
    Ok(())
}

fn map_publish_error(err: io::Error) -> SshError {
    if err.kind() == io::ErrorKind::TimedOut || is_timeout(&err) {
        SshError::Timeout
    } else if err.kind() == io::ErrorKind::Interrupted {
        SshError::Closed
    } else {
        SshError::io(err)
    }
}

fn commit_download(
    anchor: &AnchoredParent,
    tmp_file: &mut File,
    tmp_guard: &mut TempFileGuard,
    local_path: &Path,
    overwrite: bool,
    mode: Option<u32>,
    gate: PublishGate<'_>,
) -> io::Result<()> {
    let _ = local_path;
    confirm_anchor(anchor).map_err(|err| io::Error::other(err.to_string()))?;
    #[cfg(unix)]
    {
        use rustix::fs::{AtFlags, Mode, OFlags, linkat, openat, renameat};
        use rustix::io::Errno;
        use std::os::fd::AsFd as _;
        use std::os::unix::fs::PermissionsExt as _;
        if let Some(perm) = mode {
            tmp_file.set_permissions(std::fs::Permissions::from_mode(perm & 0o7777))?;
        }
        tmp_file.sync_all()?;
        publish_still_allowed(gate)?;
        let tmp_name = tmp_guard
            .name()
            .ok_or_else(|| io::Error::other("temporary download name missing"))?;
        if overwrite {
            renameat(
                anchor.dir.as_fd(),
                tmp_name,
                anchor.dir.as_fd(),
                anchor.dest_name.as_os_str(),
            )?;
            tmp_guard.disarm();
            return Ok(());
        }
        match linkat(
            anchor.dir.as_fd(),
            tmp_name,
            anchor.dir.as_fd(),
            anchor.dest_name.as_os_str(),
            AtFlags::empty(),
        ) {
            Ok(()) => {
                let _ = rustix::fs::unlinkat(anchor.dir.as_fd(), tmp_name, AtFlags::empty());
                tmp_guard.disarm();
                Ok(())
            }
            Err(Errno::NOTSUP | Errno::NOSYS | Errno::PERM | Errno::ACCESS) => {
                let bits = mode.unwrap_or(0o600) & 0o7777;
                let parent = anchor.dir.try_clone()?;
                // Re-check before creating the exclusive destination. A deadline
                // or cancel that landed during the failed link must not leave
                // a new file behind.
                publish_still_allowed(gate)?;
                let fd = openat(
                    anchor.dir.as_fd(),
                    anchor.dest_name.as_os_str(),
                    OFlags::RDWR
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    // RawMode is u16 on macOS and u32 on Linux; the mask fits both.
                    #[allow(clippy::unnecessary_cast)]
                    Mode::from_raw_mode(bits as rustix::fs::RawMode),
                )?;
                let mut dest = File::from(fd);
                let mut dest_guard = TempFileGuard::anchored(parent, anchor.dest_name.clone());
                copy_exclusive_from_open(tmp_file, &mut dest)?;
                if let Some(perm) = mode {
                    dest.set_permissions(std::fs::Permissions::from_mode(perm & 0o7777))?;
                    dest.sync_all()?;
                }
                // After the copy's `sync_all` (and the permission sync, when
                // present) and before the deletion guard is disarmed. If the
                // deadline or cancel fired during the copy, dropping the guard
                // removes the new destination and the caller returns timeout
                // or cancel.
                publish_still_allowed(gate)?;
                dest_guard.disarm();
                let _ = rustix::fs::unlinkat(anchor.dir.as_fd(), tmp_name, AtFlags::empty());
                tmp_guard.disarm();
                Ok(())
            }
            Err(err) => Err(err.into()),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        tmp_file.sync_all()?;
        publish_still_allowed(gate)?;
        if overwrite {
            std::fs::rename(tmp_guard.path(), local_path)?;
            confirm_anchor(anchor).map_err(|err| io::Error::other(err.to_string()))?;
            tmp_guard.disarm();
            return Ok(());
        }
        match std::fs::hard_link(tmp_guard.path(), local_path) {
            Ok(()) => {
                confirm_anchor(anchor).map_err(|err| io::Error::other(err.to_string()))?;
                let _ = std::fs::remove_file(tmp_guard.path());
                tmp_guard.disarm();
                Ok(())
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied
                ) =>
            {
                publish_still_allowed(gate)?;
                let mut out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(local_path)?;
                let mut dest_guard = TempFileGuard::path_only(local_path.to_path_buf());
                copy_exclusive_from_open(tmp_file, &mut out)?;
                publish_still_allowed(gate)?;
                dest_guard.disarm();
                let _ = std::fs::remove_file(tmp_guard.path());
                tmp_guard.disarm();
                Ok(())
            }
            Err(err) => Err(err),
        }
    }
}

pub(crate) fn download(
    active_slot: &mut Option<ActiveConnection>,
    budget: SftpBudget,
    remote_path: &str,
    local_path: &Path,
    options: &SftpTransferOptions,
) -> Result<SftpTransferResult, SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;
    validate_transfer_options(options)?;
    #[cfg(not(unix))]
    if options.mode.is_some() {
        return Err(SshError::argument(
            "mode is not applied to downloads on this platform",
        ));
    }
    let anchor =
        validate_local_download_target(local_path, options.overwrite, options.follow_symlinks)?;
    let hard_deadline = budget.hard_deadline;
    let cancelled = active_slot
        .as_ref()
        .ok_or(SshError::Closed)?
        .shutdown_handle
        .cancelled_flag();

    run_sftp_session(active_slot, budget, |sftp| {
        let lstat_attrs = sftp
            .lstat(remote_path)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
        let lstat = sftp_stat_from_attrs(&lstat_attrs);
        if !options.follow_symlinks && lstat.is_symlink {
            return Err(OpError::NonFatal(SshError::sftp(
                "remote path is a symbolic link",
            )));
        }
        if lstat.is_dir {
            return Err(OpError::NonFatal(SshError::sftp(
                "remote path is a directory",
            )));
        }

        let handle = sftp
            .open(remote_path, SftpOpenFlags::READ)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;

        let (mut tmp_file, mut tmp_guard) = match create_sibling_temp_file(&anchor) {
            Ok(pair) => pair,
            Err(err) => {
                return close_remote_handle(
                    sftp,
                    handle,
                    Err(OpError::NonFatal(SshError::io(err))),
                );
            }
        };

        let mut offset: u64 = 0;
        loop {
            match sftp.read(&handle, offset, SFTP_CHUNK_SIZE as u32) {
                Ok(SftpReadResult::Data(chunk)) => {
                    if chunk.is_empty() {
                        return close_remote_handle(sftp, handle, Err(empty_read_error()));
                    }
                    let new_offset = match offset.checked_add(chunk.len() as u64) {
                        Some(val) if val <= options.max_bytes => val,
                        _ => {
                            drop(tmp_file);
                            drop(tmp_guard);
                            let err =
                                SshError::limit("remote file exceeds maxBytes transfer limit");
                            return close_remote_handle(sftp, handle, Err(OpError::NonFatal(err)));
                        }
                    };
                    if let Err(err) = tmp_file.write_all(&chunk) {
                        drop(tmp_file);
                        drop(tmp_guard);
                        return close_remote_handle(
                            sftp,
                            handle,
                            Err(OpError::NonFatal(SshError::io(err))),
                        );
                    }
                    offset = new_offset;
                }
                Ok(SftpReadResult::Eof) => break,
                Err(err) => {
                    drop(tmp_file);
                    drop(tmp_guard);
                    let mapped = classify_sftp_error(err, sftp.transport_mut());
                    return close_remote_handle(sftp, handle, Err(mapped));
                }
            }
        }

        close_remote_handle(sftp, handle, Ok(()))?;

        if cancelled.load(Ordering::Acquire) {
            drop(tmp_file);
            drop(tmp_guard);
            return Err(OpError::NonFatal(SshError::Closed));
        }
        if Instant::now() >= hard_deadline {
            drop(tmp_file);
            drop(tmp_guard);
            return Err(OpError::NonFatal(SshError::Timeout));
        }
        if let Err(err) = commit_download(
            &anchor,
            &mut tmp_file,
            &mut tmp_guard,
            local_path,
            options.overwrite,
            options.mode,
            PublishGate {
                deadline: hard_deadline,
                cancelled: &cancelled,
            },
        ) {
            drop(tmp_file);
            drop(tmp_guard);
            return Err(OpError::NonFatal(map_publish_error(err)));
        }
        drop(tmp_file);

        Ok(SftpTransferResult {
            bytes_transferred: offset,
        })
    })
}

#[cfg(test)]
mod tests {
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use neotales_ssh::hostkey::Ed25519Signer;
    use neotales_ssh::session::{SessionDecision, SessionRequest};
    use neotales_ssh::sftp::{
        SSH_FX_EOF, SSH_FX_OK, SSH_FXP_CLOSE, SSH_FXP_DATA, SSH_FXP_HANDLE, SSH_FXP_INIT,
        SSH_FXP_OPEN, SSH_FXP_READ, SSH_FXP_STATUS, SSH_FXP_VERSION, SSH_FXP_WRITE,
    };
    use neotales_ssh::{
        ClientAuthMethod, ClientConfig, ServerAuthPolicy, ServerConfig, ServerSessions,
        authenticate_client, authenticate_server,
    };

    use super::*;
    use crate::ssh::{
        AuthConfig, ConnectOptions, Connection, HostTrust, SshErrorCode, Zeroizing, connect,
    };

    fn scripted_sftp(
        replies: &[(u8, u8, &'static [u8])],
        finish_channel: bool,
        operation: impl FnOnce(&mut Connection),
    ) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let signer = Ed25519Signer::from_seed(&mut [21; 32]);
        let trust = HostTrust::host_key(&signer.public_key_blob().unwrap()).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let socket = stream.try_clone().unwrap();
                let mut transport = ServerConfig::new(signer).accept(stream).unwrap();
                let policy = ServerAuthPolicy::new(4)
                    .unwrap()
                    .with_password_verifier(|candidate: &str| candidate == "pw");
                authenticate_server(&mut transport, &policy).unwrap();
                let mut sessions = ServerSessions::with_policy(transport, |req| match req {
                    SessionRequest::Subsystem { name } if name == b"sftp" => {
                        SessionDecision::accept(0)
                    }
                    _ => SessionDecision::reject(),
                });
                let mut input = Vec::new();
                let mut next = 0;
                while let Ok(event) = sessions.dispatch_one() {
                    match event {
                        SessionEvent::Data { session, data } => {
                            input.extend_from_slice(&data);
                            while input.len() >= 4 {
                                let length =
                                    u32::from_be_bytes(input[..4].try_into().unwrap()) as usize;
                                if input.len() < 4 + length {
                                    break;
                                }
                                let request = &input[4..4 + length];
                                let (expected, kind, payload) = replies[next];
                                assert_eq!(request[0], expected);
                                let mut body = vec![kind];
                                // INIT has a version but no request ID.
                                if expected != SSH_FXP_INIT {
                                    body.extend_from_slice(&request[1..5]);
                                }
                                body.extend_from_slice(payload);
                                if kind == SSH_FXP_STATUS {
                                    body.extend([0; 8]); // Empty message and language tag.
                                }
                                let mut frame = (body.len() as u32).to_be_bytes().to_vec();
                                frame.extend(body);
                                sessions.send_data(session, &frame).unwrap();
                                input.drain(..4 + length);
                                next += 1;
                                if next == replies.len() && !finish_channel {
                                    // Deliver the SFTP status, then make an SSH
                                    // channel CLOSE reply impossible.
                                    socket.shutdown(Shutdown::Write).unwrap();
                                }
                            }
                        }
                        // ServerSessions already acknowledges SSH channel CLOSE.
                        SessionEvent::Close { .. } => break,
                        _ => {}
                    }
                }
                assert_eq!(next, replies.len(), "client missed a scripted request");
            });
            let mut conn = connect(ConnectOptions::new(
                "127.0.0.1",
                port,
                "user",
                AuthConfig::Password(Zeroizing::new("pw".into())),
                trust,
            ))
            .unwrap();
            operation(&mut conn);
            drop(conn);
            server.join().unwrap();
        });
    }

    const VERSION: (u8, u8, &[u8]) = (SSH_FXP_INIT, SSH_FXP_VERSION, &3_u32.to_be_bytes());
    const HANDLE: (u8, u8, &[u8]) = (SSH_FXP_OPEN, SSH_FXP_HANDLE, b"\0\0\0\x01h");
    const EOF: (u8, u8, &[u8]) = (SSH_FXP_READ, SSH_FXP_STATUS, &SSH_FX_EOF.to_be_bytes());
    const BYTE: (u8, u8, &[u8]) = (SSH_FXP_READ, SSH_FXP_DATA, b"\0\0\0\x01x");
    const CLOSE_OK: (u8, u8, &[u8]) = (SSH_FXP_CLOSE, SSH_FXP_STATUS, &SSH_FX_OK.to_be_bytes());
    const CLOSE_DENIED: (u8, u8, &[u8]) = (
        SSH_FXP_CLOSE,
        SSH_FXP_STATUS,
        &SSH_FX_PERMISSION_DENIED.to_be_bytes(),
    );

    #[test]
    fn sftp_read_requires_acknowledged_handle_close() {
        scripted_sftp(&[VERSION, HANDLE, BYTE, EOF, CLOSE_DENIED], true, |conn| {
            let err = conn.sftp_read_file("file", 1, true).unwrap_err();
            assert_eq!(err.code(), SshErrorCode::Sftp);
            assert!(conn.is_closed());
        });
    }

    #[test]
    fn sftp_write_requires_acknowledged_handle_close() {
        const WROTE: (u8, u8, &[u8]) = (SSH_FXP_WRITE, SSH_FXP_STATUS, &SSH_FX_OK.to_be_bytes());
        scripted_sftp(&[VERSION, HANDLE, WROTE, CLOSE_DENIED], true, |conn| {
            let err = conn
                .sftp_write_file("file", b"x", &Default::default())
                .unwrap_err();
            assert_eq!(err.code(), SshErrorCode::Sftp);
            assert!(conn.is_closed());
        });
    }

    #[test]
    fn sftp_preserves_limit_over_handle_or_channel_cleanup_failure() {
        scripted_sftp(&[VERSION, HANDLE, BYTE, BYTE, CLOSE_DENIED], true, |conn| {
            let err = conn.sftp_read_file("file", 1, true).unwrap_err();
            assert_eq!(err.code(), SshErrorCode::Limit);
            assert!(
                conn.is_closed(),
                "a failed file-handle close is fatal and drops the cached channel"
            );
        });
    }

    #[test]
    fn sftp_does_not_treat_empty_data_as_eof_after_a_prefix() {
        let empty = (SSH_FXP_READ, SSH_FXP_DATA, &b"\0\0\0\0"[..]);
        scripted_sftp(&[VERSION, HANDLE, BYTE, empty, CLOSE_OK], true, |conn| {
            let err = conn.sftp_read_file("file", 1, true).unwrap_err();
            assert_eq!(err.code(), SshErrorCode::Sftp);
            assert!(
                !conn.is_closed(),
                "acknowledged cleanup leaves the connection usable"
            );
        });
    }

    #[test]
    fn sftp_channel_is_reused_across_back_to_back_calls() {
        const STAT: (u8, u8, &[u8]) = (17, 105, b"\0\0\0\0");
        scripted_sftp(&[VERSION, STAT, STAT], true, |conn| {
            let _ = conn.sftp_stat("a");
            let _ = conn.sftp_stat("b");
            assert_eq!(conn.sftp_channel_opens(), 1);
        });
    }

    #[test]
    fn sftp_channel_stream_drains_buffered_data_after_peer_close_without_error() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut key_seed = [21_u8; 32];
            let config = ServerConfig::new(Ed25519Signer::from_seed(&mut key_seed));
            let mut transport = config.accept(stream).expect("server accept");
            let policy = ServerAuthPolicy::new(4)
                .expect("policy")
                .with_password_verifier(|cand: &str| cand == "pw");
            authenticate_server(&mut transport, &policy).expect("server auth");

            let mut sessions = ServerSessions::with_policy(transport, |req| {
                if matches!(req, SessionRequest::Subsystem { name } if name == b"sftp") {
                    SessionDecision::accept(0)
                } else {
                    SessionDecision::reject()
                }
            });
            loop {
                match sessions.dispatch_one() {
                    Ok(SessionEvent::Request {
                        session,
                        accepted: true,
                        ..
                    }) => {
                        sessions
                            .send_data(session, b"buffered-sftp-reply")
                            .expect("send data");
                        sessions
                            .send_exit_status(session)
                            .expect("send exit status");
                        sessions.send_eof(session).expect("send eof");
                        sessions.send_close(session).expect("send close");
                    }
                    Ok(SessionEvent::Close { .. }) => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        });

        let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let deadline = Instant::now() + Duration::from_secs(5);
        let deadline_cell = Arc::new(Mutex::new(Some(deadline)));
        let io = DeadlineTcpStream::new(
            stream,
            Arc::clone(&deadline_cell),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        let mut key_seed = [21_u8; 32];
        let host_pub = *Ed25519Signer::from_seed(&mut key_seed).public_key();
        let mut transport = ClientConfig::new()
            .connect(
                io,
                move |key| {
                    if *key == host_pub { Ok(()) } else { Err(()) }
                },
            )
            .expect("connect");
        authenticate_client(
            &mut transport,
            "user",
            &[ClientAuthMethod::password("pw".to_owned())],
            2,
        )
        .expect("client auth");

        let sessions = Arc::new(Mutex::new(ClientSessions::new(transport)));
        let session = {
            let mut guard = sessions.lock().expect("sessions");
            open_sftp_channel(&mut guard, &deadline_cell, deadline).expect("open sftp")
        };

        let mut sftp_stream = SftpChannelStream::new(
            sessions,
            Arc::clone(&deadline_cell),
            session,
            SftpBudget {
                inactivity: Duration::from_secs(30),
                hard_deadline: Instant::now() + Duration::from_secs(30),
            },
        );
        // Dispatch until both the payload and the peer's EOF+CLOSE have arrived
        // before draining `incoming`, reproducing the buffered-close window.
        while !sftp_stream.peer_closed {
            sftp_stream.dispatch_one().expect("dispatch");
        }
        assert!(sftp_stream.peer_eof);
        assert!(sftp_stream.peer_closed);
        assert_eq!(sftp_stream.incoming.len(), b"buffered-sftp-reply".len());

        let mut drained = Vec::new();
        let mut chunk = [0_u8; 5];
        loop {
            let n = sftp_stream
                .read(&mut chunk)
                .expect("read after peer close must not send return_credit/InvalidMessage");
            if n == 0 {
                break;
            }
            drained.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(drained, b"buffered-sftp-reply");
        assert!(sftp_stream.take_fatal_error().is_none());
        sftp_stream.finish().expect("finish clean");
        server.join().expect("server thread");
    }
}
