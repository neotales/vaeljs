//! Shared cancellable `ureq` socket transport and connector.
//!
//! S3 keeps its original per-address connect-timeout mode. OTLP uses the
//! absolute-deadline mode, which reuses fetch's bounded non-blocking connect
//! and adds ≤50 ms interruptible read/write slices plus a deadline hook so
//! cancellation and shortening deadlines are visible inside every wait.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ureq::unversioned::transport::{Connector, Either, NextTimeout, Transport};

use super::FetchCancelToken;
use super::error::FetchError;

const IO_POLL_SLICE: Duration = Duration::from_millis(50);
const MAX_CONNECT_TIME: Duration = Duration::from_secs(3);

fn cancelled_io_error() -> ureq::Error {
    ureq::Error::Io(io::Error::new(
        io::ErrorKind::ConnectionAborted,
        "operation cancelled",
    ))
}

fn map_connect_error(err: FetchError) -> ureq::Error {
    match err {
        FetchError::Cancelled => cancelled_io_error(),
        FetchError::Timeout { .. } | FetchError::DnsTimeout { .. } => {
            ureq::Error::Timeout(ureq::Timeout::Connect)
        }
        FetchError::SsrfBlocked { .. } => ureq::Error::Io(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "destination blocked by policy",
        )),
        _ => ureq::Error::Io(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "connection failed",
        )),
    }
}

/// Socket transport whose reads/writes abort immediately when the paired
/// [`FetchCancelToken`] is cancelled.
pub(crate) struct CancellableSocketTransport {
    stream: Arc<TcpStream>,
    buffers: ureq::unversioned::transport::LazyBuffers,
    cancel: FetchCancelToken,
    timeout_read: Option<Duration>,
    timeout_write: Option<Duration>,
    deadline: Option<Instant>,
    deadline_hook: Option<Arc<dyn Fn() -> Instant + Send + Sync>>,
}

impl fmt::Debug for CancellableSocketTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellableSocketTransport")
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

impl Drop for CancellableSocketTransport {
    fn drop(&mut self) {
        self.cancel.clear_stream();
    }
}

impl CancellableSocketTransport {
    fn effective_deadline(&self) -> Option<Instant> {
        match (&self.deadline_hook, self.deadline) {
            (Some(hook), Some(base)) => Some(base.min(hook())),
            (Some(hook), None) => Some(hook()),
            (None, base) => base,
        }
    }

    fn check_cancel_and_deadline(&self, reason: ureq::Timeout) -> Result<(), ureq::Error> {
        if self.cancel.is_cancelled() {
            return Err(cancelled_io_error());
        }
        if let Some(deadline) = self.effective_deadline()
            && Instant::now() >= deadline
        {
            return Err(ureq::Error::Timeout(reason));
        }
        Ok(())
    }
}

impl Transport for CancellableSocketTransport {
    fn buffers(&mut self) -> &mut dyn ureq::unversioned::transport::Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        if self.deadline.is_none() && self.deadline_hook.is_none() {
            if self.cancel.is_cancelled() {
                return Err(cancelled_io_error());
            }
            use ureq::unversioned::transport::Buffers as _;
            let limit = timeout.for_write().not_zero().map(|d| *d);
            if limit != self.timeout_write {
                self.stream.set_write_timeout(limit)?;
                self.timeout_write = limit;
            }
            let output: Vec<u8> = self.buffers.output()[..amount].to_vec();
            let mut stream_ref: &TcpStream = &self.stream;
            return match stream_ref.write_all(&output) {
                Ok(()) => Ok(()),
                Err(_) if self.cancel.is_cancelled() => Err(cancelled_io_error()),
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    Err(ureq::Error::Timeout(timeout.reason))
                }
                Err(e) => Err(e.into()),
            };
        }

        self.check_cancel_and_deadline(timeout.reason)?;
        use ureq::unversioned::transport::Buffers as _;
        let output: Vec<u8> = self.buffers.output()[..amount].to_vec();
        let mut written = 0usize;
        while written < output.len() {
            self.check_cancel_and_deadline(timeout.reason)?;
            let Some(deadline) = self.effective_deadline() else {
                return Err(ureq::Error::Timeout(timeout.reason));
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ureq::Error::Timeout(timeout.reason));
            }
            let slice = remaining.min(IO_POLL_SLICE).max(Duration::from_millis(1));
            self.stream.set_write_timeout(Some(slice))?;
            let mut stream_ref: &TcpStream = &self.stream;
            match stream_ref.write(&output[written..]) {
                Ok(n) if n > 0 => written += n,
                Ok(_) => {
                    return Err(ureq::Error::Io(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "write failed",
                    )));
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(_) if self.cancel.is_cancelled() => return Err(cancelled_io_error()),
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        if self.deadline.is_none() && self.deadline_hook.is_none() {
            if self.cancel.is_cancelled() {
                return Err(cancelled_io_error());
            }
            use ureq::unversioned::transport::Buffers as _;
            let limit = timeout.for_read().not_zero().map(|d| *d);
            if limit != self.timeout_read {
                self.stream.set_read_timeout(limit)?;
                self.timeout_read = limit;
            }
            let amount = {
                let input = self.buffers.input_append_buf();
                let mut stream_ref: &TcpStream = &self.stream;
                loop {
                    match stream_ref.read(input) {
                        Ok(n) => break n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) if self.cancel.is_cancelled() => return Err(cancelled_io_error()),
                        Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                            return Err(ureq::Error::Timeout(timeout.reason));
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
            };
            if self.cancel.is_cancelled() {
                return Err(cancelled_io_error());
            }
            self.buffers.input_appended(amount);
            return Ok(amount > 0);
        }

        use ureq::unversioned::transport::Buffers as _;
        loop {
            self.check_cancel_and_deadline(timeout.reason)?;
            let Some(deadline) = self.effective_deadline() else {
                return Err(ureq::Error::Timeout(timeout.reason));
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ureq::Error::Timeout(timeout.reason));
            }
            let slice = remaining.min(IO_POLL_SLICE).max(Duration::from_millis(1));
            self.stream.set_read_timeout(Some(slice))?;
            let amount = {
                let input = self.buffers.input_append_buf();
                let mut stream_ref: &TcpStream = &self.stream;
                match stream_ref.read(input) {
                    Ok(n) => n,
                    Err(err)
                        if matches!(
                            err.kind(),
                            io::ErrorKind::Interrupted
                                | io::ErrorKind::WouldBlock
                                | io::ErrorKind::TimedOut
                        ) =>
                    {
                        continue;
                    }
                    Err(_) if self.cancel.is_cancelled() => return Err(cancelled_io_error()),
                    Err(err) => return Err(err.into()),
                }
            };
            if self.cancel.is_cancelled() {
                return Err(cancelled_io_error());
            }
            self.buffers.input_appended(amount);
            return Ok(amount > 0);
        }
    }

    fn is_open(&mut self) -> bool {
        if self.cancel.is_cancelled() {
            return false;
        }
        if let Some(deadline) = self.effective_deadline()
            && Instant::now() >= deadline
        {
            return false;
        }
        let was_nonblocking = self.stream.set_nonblocking(true).is_err();
        if was_nonblocking {
            return false;
        }
        let mut buf = [0u8; 1];
        let mut stream_ref: &TcpStream = &self.stream;
        let open =
            matches!(stream_ref.read(&mut buf), Err(e) if e.kind() == io::ErrorKind::WouldBlock);
        let _ = self.stream.set_nonblocking(false);
        open
    }

    fn is_tls(&self) -> bool {
        false
    }
}

#[derive(Clone)]
#[allow(dead_code)]
enum ConnectMode {
    S3,
    Otlp {
        deadline: Instant,
        deadline_hook: Option<Arc<dyn Fn() -> Instant + Send + Sync>>,
    },
}

/// Connector producing [`CancellableSocketTransport`]s. The socket is
/// attached to the paired cancel token at connect time and registered as a
/// ureq shutdown handle, so cancellation (or `Agent::shutdown`) wakes blocked
/// reads immediately.
pub(crate) struct CancellableSocketConnector {
    cancel: FetchCancelToken,
    mode: ConnectMode,
}

impl fmt::Debug for CancellableSocketConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellableSocketConnector")
            .finish_non_exhaustive()
    }
}

impl CancellableSocketConnector {
    /// Original S3 connector mode: per-address `connect_timeout` from ureq's
    /// connection details, with no absolute deadline hook.
    #[allow(dead_code)]
    pub(crate) fn s3(cancel: FetchCancelToken) -> Self {
        Self {
            cancel,
            mode: ConnectMode::S3,
        }
    }

    /// OTLP mode: absolute deadline and optional shortening hook, using the
    /// shared bounded non-blocking connect from `fetch`.
    #[allow(dead_code)]
    pub(crate) fn otlp(
        cancel: FetchCancelToken,
        deadline: Instant,
        deadline_hook: Option<Arc<dyn Fn() -> Instant + Send + Sync>>,
    ) -> Self {
        Self {
            cancel,
            mode: ConnectMode::Otlp {
                deadline,
                deadline_hook,
            },
        }
    }
}

impl<In: Transport> Connector<In> for CancellableSocketConnector {
    type Out = Either<In, CancellableSocketTransport>;

    fn connect(
        &self,
        details: &ureq::unversioned::transport::ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        if let Some(transport) = chained {
            return Ok(Some(Either::A(transport)));
        }
        if self.cancel.is_cancelled() {
            return Err(cancelled_io_error());
        }

        let (stream, deadline, deadline_hook) = match &self.mode {
            ConnectMode::S3 => {
                let per_addr_timeout = details.timeout.not_zero().map(|d| *d);
                let mut last_err: Option<ureq::Error> = None;
                let mut connected: Option<TcpStream> = None;
                for addr in details.addrs.iter() {
                    if self.cancel.is_cancelled() {
                        return Err(cancelled_io_error());
                    }
                    let attempt = match per_addr_timeout {
                        Some(when) => TcpStream::connect_timeout(addr, when),
                        None => TcpStream::connect(addr),
                    };
                    match attempt {
                        Ok(stream) => {
                            connected = Some(stream);
                            break;
                        }
                        Err(e) => last_err = Some(e.into()),
                    }
                }
                let stream = connected.ok_or_else(|| {
                    last_err.unwrap_or_else(|| {
                        ureq::Error::Io(io::Error::new(
                            io::ErrorKind::ConnectionRefused,
                            "no resolved addresses",
                        ))
                    })
                })?;
                (stream, None, None)
            }
            ConnectMode::Otlp {
                deadline,
                deadline_hook,
            } => {
                let hook_now = deadline_hook
                    .as_ref()
                    .map_or(*deadline, |hook| (*deadline).min(hook()));
                let connect_deadline = Instant::now()
                    .checked_add(MAX_CONNECT_TIME)
                    .map_or(hook_now, |cap| cap.min(hook_now));
                let addrs: Vec<SocketAddr> = details.addrs.iter().copied().collect();
                let hook_ref: Option<&dyn Fn() -> Instant> =
                    deadline_hook.as_deref().map(|f| f as &dyn Fn() -> Instant);
                let stream = super::connect_addrs_with_deadline_hook(
                    &addrs,
                    connect_deadline,
                    &self.cancel,
                    "https://collector.invalid/",
                    hook_ref,
                )
                .map_err(map_connect_error)?;
                (stream, Some(*deadline), deadline_hook.clone())
            }
        };

        if details.config.no_delay() {
            let _ = stream.set_nodelay(true);
        }
        self.cancel
            .attach_stream(&stream)
            .map_err(|_| cancelled_io_error())?;
        let shared = Arc::new(stream);
        (details.register_shutdown)(Arc::downgrade(&shared)
            as std::sync::Weak<dyn ureq::unversioned::transport::ShutdownHandle>)?;
        let transport = CancellableSocketTransport {
            stream: shared,
            buffers: ureq::unversioned::transport::LazyBuffers::new(
                details.config.input_buffer_size(),
                details.config.output_buffer_size(),
            ),
            cancel: self.cancel.clone(),
            timeout_read: None,
            timeout_write: None,
            deadline,
            deadline_hook,
        };
        Ok(Some(Either::B(transport)))
    }
}
