//! Isolated Unix non-blocking TCP connect helper with bounded 50 ms `poll`
//! cancellation slices so `pub mod fetch` remains `#![forbid(unsafe_code)]`.

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CONNECT_POLL_SLICE: Duration = Duration::from_millis(50);

/// Opens a blocking [`TcpStream`] to `addr` using a non-blocking `connect`
/// polled in 50 ms slices so `cancel` and `deadline` interrupt stalled
/// handshakes promptly.
#[allow(unsafe_code)]
pub(crate) fn connect_nonblocking_unix(
    addr: SocketAddr,
    deadline: Instant,
    cancel: &AtomicBool,
    deadline_hook: Option<&dyn Fn() -> Instant>,
) -> io::Result<TcpStream> {
    let effective = |base: Instant| deadline_hook.map_or(base, |hook| base.min(hook()));
    if cancel.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "fetch cancelled",
        ));
    }
    if Instant::now() >= effective(deadline) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "TCP connect timed out",
        ));
    }

    let domain = match addr {
        SocketAddr::V4(_) => libc::AF_INET,
        SocketAddr::V6(_) => libc::AF_INET6,
    };

    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    ))]
    let sock_type = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    )))]
    let sock_type = libc::SOCK_STREAM;

    // SAFETY: `libc::socket` takes integer constants and returns either `-1` on
    // error or a newly allocated file descriptor immediately wrapped in `OwnedFd`.
    let raw_fd = unsafe { libc::socket(domain, sock_type, 0) };
    if raw_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw_fd` was just returned by `libc::socket` (`>= 0`) and is owned exclusively here.
    let owned_fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let fd = owned_fd.as_raw_fd();

    // Set FD_CLOEXEC (fallback for targets without atomic SOCK_CLOEXEC) and O_NONBLOCK.
    // SAFETY: `fd` is a valid open socket descriptor owned by `owned_fd`.
    unsafe {
        #[cfg(not(any(
            target_os = "linux",
            target_os = "android",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        )))]
        {
            let fd_flags = libc::fcntl(fd, libc::F_GETFD);
            if fd_flags < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let fl_flags = libc::fcntl(fd, libc::F_GETFL);
        if fl_flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(fd, libc::F_SETFL, fl_flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }

    let connect_rc = match addr {
        SocketAddr::V4(v4) => {
            // SAFETY: `sockaddr_in` is a POD C struct initialized with zeroed padding before setting fields.
            let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            sa.sin_family = libc::AF_INET as libc::sa_family_t;
            sa.sin_port = v4.port().to_be();
            sa.sin_addr = libc::in_addr {
                s_addr: u32::from_ne_bytes(v4.ip().octets()),
            };
            let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            // SAFETY: `fd` is open and `&raw const sa` points to a valid initialized `sockaddr_in` of size `len`.
            unsafe { libc::connect(fd, (&raw const sa).cast::<libc::sockaddr>(), len) }
        }
        SocketAddr::V6(v6) => {
            // SAFETY: `sockaddr_in6` is a POD C struct initialized with zeroed padding before setting fields.
            let mut sa: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
            sa.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            sa.sin6_port = v6.port().to_be();
            sa.sin6_flowinfo = v6.flowinfo();
            sa.sin6_addr = libc::in6_addr {
                s6_addr: v6.ip().octets(),
            };
            sa.sin6_scope_id = v6.scope_id();
            let len = std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t;
            // SAFETY: `fd` is open and `&raw const sa` points to a valid initialized `sockaddr_in6` of size `len`.
            unsafe { libc::connect(fd, (&raw const sa).cast::<libc::sockaddr>(), len) }
        }
    };

    if connect_rc < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(err);
        }

        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "fetch cancelled",
                ));
            }
            let effective_deadline = effective(deadline);
            let Some(remaining) = effective_deadline.checked_duration_since(Instant::now()) else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "TCP connect timed out",
                ));
            };
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "TCP connect timed out",
                ));
            }

            let slice = remaining.min(CONNECT_POLL_SLICE);
            let timeout_ms = i32::try_from(slice.as_millis().max(1)).unwrap_or(i32::MAX);
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: `pfd` is a valid stack-allocated `pollfd` for open descriptor `fd`.
            let rc = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
            if rc < 0 {
                let poll_err = io::Error::last_os_error();
                if poll_err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(poll_err);
            }
            if cancel.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "fetch cancelled",
                ));
            }
            if rc == 0 {
                continue;
            }

            let mut so_err: libc::c_int = 0;
            let mut optlen = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
            // SAFETY: `fd` is open and `so_err`/`optlen` are valid writable stack locations.
            let grc = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&raw mut so_err).cast::<libc::c_void>(),
                    &raw mut optlen,
                )
            };
            if grc < 0 {
                return Err(io::Error::last_os_error());
            }
            if so_err != 0 {
                return Err(io::Error::from_raw_os_error(so_err));
            }
            break;
        }
    }

    let stream = TcpStream::from(owned_fd);
    stream.set_nonblocking(false)?;
    Ok(stream)
}
