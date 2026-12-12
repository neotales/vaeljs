//! Synchronous SFTP v3 operations over an authenticated SSH session channel.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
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

const SFTP_CHUNK_SIZE: usize = 32 * 1024;
const TEMP_FILE_ATTEMPTS: usize = 64;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

enum OpError {
    NonFatal(SshError),
    Fatal(SshError),
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn path(&self) -> &Path {
        self.path
            .as_deref()
            .expect("temp file path accessed before disarm")
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(ref path) = self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Byte-stream adapter bridging one SSH `"sftp"` subsystem session channel to
/// `neotales_ssh::sftp::SftpClient`.
struct SftpChannelStream<'a> {
    sessions: &'a mut ClientSessions<ClientTransport<DeadlineTcpStream>>,
    deadline_cell: &'a Arc<Mutex<Option<Instant>>>,
    session: u32,
    deadline: Instant,
    incoming: VecDeque<u8>,
    peer_eof: bool,
    peer_closed: bool,
    fatal_error: Option<SshError>,
}

impl<'a> SftpChannelStream<'a> {
    fn new(
        sessions: &'a mut ClientSessions<ClientTransport<DeadlineTcpStream>>,
        deadline_cell: &'a Arc<Mutex<Option<Instant>>>,
        session: u32,
        deadline: Instant,
    ) -> Self {
        Self {
            sessions,
            deadline_cell,
            session,
            deadline,
            incoming: VecDeque::new(),
            peer_eof: false,
            peer_closed: false,
            fatal_error: None,
        }
    }

    fn take_fatal_error(&mut self) -> Option<SshError> {
        self.fatal_error.take()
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
        if let Err(err) = set_deadline(self.deadline_cell, self.deadline) {
            return Err(self.fail(err));
        }
        let event = match self.sessions.dispatch_one() {
            Ok(event) => event,
            Err(err) => {
                let mapped = map_session_error(err, self.deadline);
                return Err(self.fail(mapped));
            }
        };
        match event {
            SessionEvent::Data { session, data } if session == self.session => {
                self.incoming.extend(data);
            }
            SessionEvent::ExtendedData { session, data, .. } if session == self.session => {
                if let Err(err) =
                    return_credit(self.sessions, self.session, data.len(), self.deadline)
                {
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
        set_deadline(self.deadline_cell, self.deadline)?;
        self.sessions
            .send_close(self.session)
            .map_err(|err| map_session_error(err, self.deadline))?;
        if self.peer_closed {
            return Ok(());
        }
        loop {
            set_deadline(self.deadline_cell, self.deadline)?;
            match self
                .sessions
                .dispatch_one()
                .map_err(|err| map_session_error(err, self.deadline))?
            {
                SessionEvent::Close { session } if session == self.session => return Ok(()),
                SessionEvent::Data { session, data }
                | SessionEvent::ExtendedData { session, data, .. }
                    if session == self.session =>
                {
                    return_credit(self.sessions, self.session, data.len(), self.deadline)?;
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

impl Read for SftpChannelStream<'_> {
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
        for dst in &mut buf[..count] {
            *dst = self
                .incoming
                .pop_front()
                .ok_or_else(|| io::Error::other("missing buffered SFTP byte"))?;
        }
        if !self.peer_eof && !self.peer_closed {
            if let Err(err) = set_deadline(self.deadline_cell, self.deadline) {
                return Err(self.fail(err));
            }
            if let Err(err) = return_credit(self.sessions, self.session, count, self.deadline) {
                return Err(self.fail(err));
            }
        }
        Ok(count)
    }
}

impl Write for SftpChannelStream<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let Some(state) = self.sessions.connection().channel(self.session) else {
                return Err(self.fail(SshError::Session));
            };
            let count = buf
                .len()
                .min(state.remote_window() as usize)
                .min(state.remote_maximum_packet_size() as usize)
                .min(MAX_CHANNEL_DATA_SIZE);
            if count > 0 {
                if let Err(err) = set_deadline(self.deadline_cell, self.deadline) {
                    return Err(self.fail(err));
                }
                return self
                    .sessions
                    .send_data(self.session, &buf[..count])
                    .map_err(|err| {
                        let mapped = map_session_error(err, self.deadline);
                        self.fail(mapped)
                    });
            }
            if self.peer_eof || self.peer_closed || state.remote_maximum_packet_size() == 0 {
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

fn classify_sftp_error(error: SftpError, stream: &mut SftpChannelStream<'_>) -> OpError {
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

fn close_remote_handle(
    sftp: &mut SftpClient<&mut SftpChannelStream<'_>>,
    handle: SftpHandle,
) -> Result<(), OpError> {
    match sftp.close(handle) {
        Ok(()) | Err(SftpError::Status(_)) => Ok(()),
        Err(err) => Err(classify_sftp_error(err, sftp.transport_mut())),
    }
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

fn run_sftp_session<R, F>(
    active_slot: &mut Option<ActiveConnection>,
    sftp_timeout: Duration,
    op: F,
) -> Result<R, SshError>
where
    F: FnOnce(&mut SftpClient<&mut SftpChannelStream<'_>>) -> Result<R, OpError>,
{
    let Some(mut active) = active_slot.take() else {
        return Err(SshError::Closed);
    };

    let deadline = Instant::now() + sftp_timeout;
    let session = open_sftp_channel(&mut active.sessions, &active.deadline, deadline)?;

    let mut sftp_stream =
        SftpChannelStream::new(&mut active.sessions, &active.deadline, session, deadline);
    let mut sftp = match SftpClient::connect(&mut sftp_stream) {
        Ok(client) => client,
        Err(err) => {
            let classified = classify_sftp_error(err, &mut sftp_stream);
            return match classified {
                OpError::NonFatal(e) => match sftp_stream.finish() {
                    Ok(()) => {
                        *active_slot = Some(active);
                        Err(e)
                    }
                    Err(finish_err) => Err(finish_err),
                },
                OpError::Fatal(e) => Err(e),
            };
        }
    };

    let op_result = op(&mut sftp);
    drop(sftp);

    match op_result {
        Ok(value) => match sftp_stream.finish() {
            Ok(()) => {
                *active_slot = Some(active);
                Ok(value)
            }
            Err(err) => Err(err),
        },
        Err(OpError::NonFatal(err)) => match sftp_stream.finish() {
            Ok(()) => {
                *active_slot = Some(active);
                Err(err)
            }
            Err(finish_err) => Err(finish_err),
        },
        Err(OpError::Fatal(err)) => Err(err),
    }
}

pub(crate) fn stat(
    active_slot: &mut Option<ActiveConnection>,
    sftp_timeout: Duration,
    remote_path: &str,
) -> Result<SftpStat, SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;

    run_sftp_session(active_slot, sftp_timeout, |sftp| {
        let attrs = sftp
            .stat(remote_path)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
        Ok(sftp_stat_from_attrs(&attrs))
    })
}

/// Close a remotely opened handle on success and recoverable failures. Only
/// a broken session (including a failed close exchange) supersedes an error.
fn with_remote_handle<R>(
    sftp: &mut SftpClient<&mut SftpChannelStream<'_>>,
    path: &str,
    flags: SftpOpenFlags,
    attrs: &SftpAttributes,
    op: impl FnOnce(&mut SftpClient<&mut SftpChannelStream<'_>>, &SftpHandle) -> Result<R, OpError>,
) -> Result<R, OpError> {
    let handle = sftp
        .open_with_attributes(path, flags, attrs)
        .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
    let result = op(sftp, &handle);
    if !matches!(result, Err(OpError::Fatal(_))) {
        close_remote_handle(sftp, handle)?;
    }
    result
}

pub(crate) fn read_file(
    active: &mut Option<ActiveConnection>,
    timeout: Duration,
    path: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, SshError> {
    if active.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(path)?;
    validate_memory_limit(max_bytes)?;
    run_sftp_session(active, timeout, |sftp| {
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
                    let SftpReadResult::Data(chunk) = reply else {
                        return Ok(bytes);
                    };
                    if chunk.is_empty() {
                        return Ok(bytes);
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
    timeout: Duration,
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
    run_sftp_session(active, timeout, |sftp| {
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
    sftp_timeout: Duration,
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

    run_sftp_session(active_slot, sftp_timeout, |sftp| {
        let handle = sftp
            .opendir(remote_path)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))?;
        let mut entries = Vec::new();
        loop {
            match sftp.readdir_result(&handle) {
                Ok(SftpReadDirResult::Eof) => break,
                Ok(SftpReadDirResult::Entries(batch)) => {
                    for entry in batch {
                        let name = String::from_utf8_lossy(&entry.name).into_owned();
                        if name == "." || name == ".." {
                            continue;
                        }
                        if entries.len() >= cap {
                            close_remote_handle(sftp, handle)?;
                            return Err(OpError::NonFatal(SshError::limit(
                                "SFTP directory listing exceeded entry limit",
                            )));
                        }
                        entries.push(SftpDirEntry {
                            name,
                            long_name: String::from_utf8_lossy(&entry.long_name).into_owned(),
                            stat: sftp_stat_from_attrs(&entry.attributes),
                        });
                    }
                }
                Err(err) => {
                    let mapped = classify_sftp_error(err, sftp.transport_mut());
                    if matches!(mapped, OpError::NonFatal(_)) {
                        close_remote_handle(sftp, handle)?;
                    }
                    return Err(mapped);
                }
            }
        }
        close_remote_handle(sftp, handle)?;
        Ok(entries)
    })
}

pub(crate) fn mkdir(
    active_slot: &mut Option<ActiveConnection>,
    sftp_timeout: Duration,
    remote_path: &str,
    mode: Option<u32>,
) -> Result<(), SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;

    run_sftp_session(active_slot, sftp_timeout, |sftp| {
        let res = match mode {
            Some(perm) => {
                let attrs = SftpAttributes::new().with_permissions(Some(perm & 0o7777));
                sftp.mkdir(remote_path, &attrs)
            }
            None => sftp.mkdir_default(remote_path),
        };
        res.map_err(|err| classify_sftp_error(err, sftp.transport_mut()))
    })
}

pub(crate) fn remove(
    active_slot: &mut Option<ActiveConnection>,
    sftp_timeout: Duration,
    remote_path: &str,
) -> Result<(), SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;

    run_sftp_session(active_slot, sftp_timeout, |sftp| {
        sftp.remove(remote_path)
            .map_err(|err| classify_sftp_error(err, sftp.transport_mut()))
    })
}

pub(crate) fn rmdir(
    active_slot: &mut Option<ActiveConnection>,
    sftp_timeout: Duration,
    remote_path: &str,
) -> Result<(), SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;

    run_sftp_session(active_slot, sftp_timeout, |sftp| {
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
    let file = {
        let mut opts = OpenOptions::new();
        opts.read(true);
        #[cfg(windows)]
        if !follow_symlinks {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        opts.open(local_path).map_err(SshError::io)?
    };
    let fmeta = file.metadata().map_err(SshError::io)?;
    if !follow_symlinks && fmeta.file_type().is_symlink() {
        return Err(SshError::io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local path must not be a symbolic link",
        )));
    }
    if !fmeta.is_file() {
        return Err(SshError::io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local path must refer to a regular file",
        )));
    }
    #[cfg(unix)]
    if !follow_symlinks {
        use std::os::unix::fs::MetadataExt as _;
        if (lmeta.dev(), lmeta.ino()) != (fmeta.dev(), fmeta.ino()) {
            return Err(SshError::io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local path changed while opening",
            )));
        }
    }
    Ok((file, fmeta.len()))
}

pub(crate) fn upload(
    active_slot: &mut Option<ActiveConnection>,
    sftp_timeout: Duration,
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
        .map(|perm| SftpAttributes::new().with_permissions(Some(perm & 0o7777)))
        .unwrap_or_default();

    run_sftp_session(active_slot, sftp_timeout, |sftp| {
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
                    close_remote_handle(sftp, handle)?;
                    return Err(OpError::NonFatal(SshError::io(err)));
                }
            };
            let new_offset = offset
                .checked_add(n as u64)
                .ok_or_else(|| OpError::NonFatal(SshError::default_limit()))?;
            if new_offset > options.max_bytes {
                close_remote_handle(sftp, handle)?;
                return Err(OpError::NonFatal(SshError::limit(
                    "local file exceeds maxBytes transfer limit",
                )));
            }
            if let Err(err) = sftp.write(&handle, offset, &buf[..n]) {
                let mapped = classify_sftp_error(err, sftp.transport_mut());
                if matches!(mapped, OpError::NonFatal(_)) {
                    close_remote_handle(sftp, handle)?;
                }
                return Err(mapped);
            }
            offset = new_offset;
        }

        close_remote_handle(sftp, handle)?;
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
) -> Result<PathBuf, SshError> {
    if local_path.file_name().is_none() {
        return Err(SshError::argument("localPath must include a file name"));
    }
    let parent = match local_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent_meta = std::fs::metadata(parent).map_err(SshError::io)?;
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
    Ok(parent.to_path_buf())
}

fn create_sibling_temp_file(parent_dir: &Path) -> io::Result<(File, TempFileGuard)> {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    for _ in 0..TEMP_FILE_ATTEMPTS {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent_dir.join(format!(".vael-sftp-{pid}-{nanos:x}-{seq}.tmp"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => return Ok((file, TempFileGuard::new(candidate))),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "unable to allocate unique temporary download file",
    ))
}

pub(crate) fn download(
    active_slot: &mut Option<ActiveConnection>,
    sftp_timeout: Duration,
    remote_path: &str,
    local_path: &Path,
    options: &SftpTransferOptions,
) -> Result<SftpTransferResult, SshError> {
    if active_slot.is_none() {
        return Err(SshError::Closed);
    }
    validate_remote_path(remote_path)?;
    validate_transfer_options(options)?;
    let parent_dir =
        validate_local_download_target(local_path, options.overwrite, options.follow_symlinks)?;

    run_sftp_session(active_slot, sftp_timeout, |sftp| {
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

        let (mut tmp_file, mut tmp_guard) = match create_sibling_temp_file(&parent_dir) {
            Ok(pair) => pair,
            Err(err) => {
                close_remote_handle(sftp, handle)?;
                return Err(OpError::NonFatal(SshError::io(err)));
            }
        };

        let mut offset: u64 = 0;
        loop {
            match sftp.read(&handle, offset, SFTP_CHUNK_SIZE as u32) {
                Ok(SftpReadResult::Data(chunk)) => {
                    if chunk.is_empty() {
                        break;
                    }
                    let new_offset = match offset.checked_add(chunk.len() as u64) {
                        Some(val) if val <= options.max_bytes => val,
                        _ => {
                            drop(tmp_file);
                            drop(tmp_guard);
                            close_remote_handle(sftp, handle)?;
                            return Err(OpError::NonFatal(SshError::limit(
                                "remote file exceeds maxBytes transfer limit",
                            )));
                        }
                    };
                    if let Err(err) = tmp_file.write_all(&chunk) {
                        drop(tmp_file);
                        drop(tmp_guard);
                        close_remote_handle(sftp, handle)?;
                        return Err(OpError::NonFatal(SshError::io(err)));
                    }
                    offset = new_offset;
                }
                Ok(SftpReadResult::Eof) => break,
                Err(err) => {
                    drop(tmp_file);
                    drop(tmp_guard);
                    let mapped = classify_sftp_error(err, sftp.transport_mut());
                    if matches!(mapped, OpError::NonFatal(_)) {
                        close_remote_handle(sftp, handle)?;
                    }
                    return Err(mapped);
                }
            }
        }

        close_remote_handle(sftp, handle)?;

        #[cfg(unix)]
        if let Some(perm) = options.mode {
            use std::os::unix::fs::PermissionsExt as _;
            let perms = std::fs::Permissions::from_mode(perm & 0o7777);
            if let Err(err) = tmp_file.set_permissions(perms) {
                drop(tmp_file);
                drop(tmp_guard);
                return Err(OpError::NonFatal(SshError::io(err)));
            }
        }

        if let Err(err) = tmp_file.sync_all() {
            drop(tmp_file);
            drop(tmp_guard);
            return Err(OpError::NonFatal(SshError::io(err)));
        }
        drop(tmp_file);

        if options.overwrite {
            if let Err(err) = std::fs::rename(tmp_guard.path(), local_path) {
                drop(tmp_guard);
                return Err(OpError::NonFatal(SshError::io(err)));
            }
            tmp_guard.disarm();
        } else {
            if let Err(err) = std::fs::hard_link(tmp_guard.path(), local_path) {
                drop(tmp_guard);
                return Err(OpError::NonFatal(SshError::io(err)));
            }
            let _ = std::fs::remove_file(tmp_guard.path());
            tmp_guard.disarm();
        }

        Ok(SftpTransferResult {
            bytes_transferred: offset,
        })
    })
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    use neotales_ssh::hostkey::Ed25519Signer;
    use neotales_ssh::session::{SessionDecision, SessionRequest};
    use neotales_ssh::{
        ClientAuthMethod, ClientConfig, ServerAuthPolicy, ServerConfig, ServerSessions,
        authenticate_client, authenticate_server,
    };

    use super::*;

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

        let mut sessions = ClientSessions::new(transport);
        let session =
            open_sftp_channel(&mut sessions, &deadline_cell, deadline).expect("open sftp");

        let mut sftp_stream =
            SftpChannelStream::new(&mut sessions, &deadline_cell, session, deadline);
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
