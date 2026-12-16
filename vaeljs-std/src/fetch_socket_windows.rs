//! Isolated Windows non-blocking TCP connect helper with bounded 50 ms
//! `WSAPoll` cancellation slices so `pub mod fetch` remains
//! `#![forbid(unsafe_code)]`.

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::os::windows::io::{FromRawSocket, RawSocket};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, FIONBIO, INVALID_SOCKET, IPPROTO_TCP, POLLERR, POLLHUP, POLLOUT, SO_ERROR,
    SOCK_STREAM, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKET, SOCKET_ERROR, SOL_SOCKET,
    WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSADATA, WSAEINPROGRESS, WSAEINTR,
    WSAEWOULDBLOCK, WSAGetLastError, WSAPOLLFD, WSAPoll, WSASocketW, WSAStartup, closesocket,
    connect, getsockopt, ioctlsocket,
};

const CONNECT_POLL_SLICE: Duration = Duration::from_millis(50);

#[allow(unsafe_code)]
fn ensure_winsock_initialized() -> io::Result<()> {
    static WSA_INIT: OnceLock<Result<(), i32>> = OnceLock::new();
    let res = *WSA_INIT.get_or_init(|| {
        let mut data = WSADATA::default();
        // SAFETY: `data` is a valid zero-initialized `WSADATA` struct on the stack.
        let rc = unsafe { WSAStartup(0x0202, &raw mut data) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    });
    res.map_err(io::Error::from_raw_os_error)
}

struct SocketGuard(Option<SOCKET>);

impl SocketGuard {
    fn take(&mut self) -> Option<SOCKET> {
        self.0.take()
    }
}

impl Drop for SocketGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if let Some(sock) = self.0.take() {
            // SAFETY: `sock` is exclusively owned by this guard and not yet transferred to `TcpStream`.
            unsafe {
                let _ = closesocket(sock);
            }
        }
    }
}

/// Opens a blocking [`TcpStream`] to `addr` using a non-blocking WinSock
/// `connect` polled in 50 ms `WSAPoll` slices so `cancel` and `deadline`
/// interrupt stalled handshakes promptly.
#[allow(unsafe_code)]
pub(crate) fn connect_nonblocking_windows(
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

    ensure_winsock_initialized()?;

    let af = match addr {
        SocketAddr::V4(_) => i32::from(AF_INET),
        SocketAddr::V6(_) => i32::from(AF_INET6),
    };

    // SAFETY: `WSASocketW` initializes a non-inheritable overlapped TCP socket
    // (required for `SO_RCVTIMEO`/`SO_SNDTIMEO` to apply on connected I/O);
    // wrapped immediately in `SocketGuard`.
    let raw_sock = unsafe {
        WSASocketW(
            af,
            SOCK_STREAM,
            IPPROTO_TCP,
            std::ptr::null(),
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    };
    if raw_sock == INVALID_SOCKET {
        // SAFETY: Called immediately after WinSock failure on this thread.
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    let mut sock_guard = SocketGuard(Some(raw_sock));

    let mut nonblocking: u32 = 1;
    // SAFETY: `raw_sock` is valid and `nonblocking` points to a valid `u32` flag.
    if unsafe { ioctlsocket(raw_sock, FIONBIO, &raw mut nonblocking) } == SOCKET_ERROR {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }

    let connect_rc = match addr {
        SocketAddr::V4(v4) => {
            let mut sa = SOCKADDR_IN {
                sin_family: AF_INET,
                sin_port: v4.port().to_be(),
                ..SOCKADDR_IN::default()
            };
            sa.sin_addr.S_un.S_addr = u32::from_ne_bytes(v4.ip().octets());
            let len = i32::try_from(std::mem::size_of::<SOCKADDR_IN>()).unwrap_or(16);
            // SAFETY: `raw_sock` is open and `&raw const sa` points to a valid `SOCKADDR_IN` of size `len`.
            unsafe { connect(raw_sock, (&raw const sa).cast::<SOCKADDR>(), len) }
        }
        SocketAddr::V6(v6) => {
            let mut sa = SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                sin6_port: v6.port().to_be(),
                sin6_flowinfo: v6.flowinfo(),
                ..SOCKADDR_IN6::default()
            };
            sa.sin6_addr.u.Byte = v6.ip().octets();
            sa.Anonymous.sin6_scope_id = v6.scope_id();
            let len = i32::try_from(std::mem::size_of::<SOCKADDR_IN6>()).unwrap_or(28);
            // SAFETY: `raw_sock` is open and `&raw const sa` points to a valid `SOCKADDR_IN6` of size `len`.
            unsafe { connect(raw_sock, (&raw const sa).cast::<SOCKADDR>(), len) }
        }
    };

    if connect_rc == SOCKET_ERROR {
        // SAFETY: Called immediately after `connect` returned `SOCKET_ERROR`.
        let wsa_err = unsafe { WSAGetLastError() };
        if wsa_err != WSAEWOULDBLOCK && wsa_err != WSAEINPROGRESS {
            return Err(io::Error::from_raw_os_error(wsa_err));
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
            let mut pfd = WSAPOLLFD {
                fd: raw_sock,
                events: POLLOUT,
                revents: 0,
            };
            // SAFETY: `pfd` is a valid stack-allocated `WSAPOLLFD` for open socket `raw_sock`.
            let rc = unsafe { WSAPoll(&raw mut pfd, 1, timeout_ms) };
            if rc == SOCKET_ERROR {
                // SAFETY: Called immediately after `WSAPoll` failed.
                let poll_err = unsafe { WSAGetLastError() };
                if poll_err == WSAEINTR {
                    continue;
                }
                return Err(io::Error::from_raw_os_error(poll_err));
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

            let mut so_err: i32 = 0;
            let mut optlen = i32::try_from(std::mem::size_of::<i32>()).unwrap_or(4);
            // SAFETY: `raw_sock` is open and `so_err`/`optlen` are valid writable stack locations.
            let grc = unsafe {
                getsockopt(
                    raw_sock,
                    SOL_SOCKET,
                    SO_ERROR,
                    (&raw mut so_err).cast::<u8>(),
                    &raw mut optlen,
                )
            };
            if grc == SOCKET_ERROR {
                return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
            }
            if so_err != 0 {
                return Err(io::Error::from_raw_os_error(so_err));
            }
            if (pfd.revents & (POLLERR | POLLHUP)) != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    "TCP connect failed",
                ));
            }
            if (pfd.revents & POLLOUT) != 0 {
                break;
            }
        }
    }

    let mut blocking: u32 = 0;
    // SAFETY: `raw_sock` is connected and exclusively owned; restore blocking mode before `TcpStream` handoff.
    if unsafe { ioctlsocket(raw_sock, FIONBIO, &raw mut blocking) } == SOCKET_ERROR {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }

    let owned_raw = sock_guard
        .take()
        .ok_or_else(|| io::Error::other("socket already consumed"))?;
    // SAFETY: `owned_raw` is an open, connected, blocking WinSock TCP socket exclusively owned here.
    let stream = unsafe { TcpStream::from_raw_socket(owned_raw as RawSocket) };
    Ok(stream)
}
