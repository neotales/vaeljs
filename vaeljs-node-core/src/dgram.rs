//! Shared native UDP configuration and handle limits; engines own I/O scheduling.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use socket2::{Domain, Protocol, SockRef, Socket, Type};

#[cfg(unix)]
/// Borrows a native socket for options not exposed by the engine transport.
pub fn socket_ref<T: std::os::fd::AsFd>(socket: &T) -> SockRef<'_> {
    SockRef::from(socket)
}

#[cfg(windows)]
/// Borrows a native socket for options not exposed by the engine transport.
pub fn socket_ref<T: std::os::windows::io::AsSocket>(socket: &T) -> SockRef<'_> {
    SockRef::from(socket)
}

/// Maximum logical handles in one runtime, including unbound sockets.
/// Sized far above the old hard 64 ceiling (Node has no logical limit
/// beyond `RLIMIT_NOFILE`) while still bounding FD use per runtime;
/// exceeding it reports `ERR_SOCKET_DGRAM_LIMIT`, distinct from real
/// OS `EMFILE` pressure so callers do not retry pointlessly.
pub const MAX_OPEN_DGRAM_SOCKETS: usize = 512;
/// Maximum accepted IPv4 payload in bytes (65 535 − 20 − 8).
pub const MAX_DGRAM_PAYLOAD: usize = 65_507;
/// Maximum accepted IPv6 payload in bytes (65 535 − 8, no IP header
/// allowance deducted from the UDP length field).
pub const MAX_DGRAM_PAYLOAD_V6: usize = 65_527;
/// Large enough to detect oversized IPv6 packets without truncating them.
pub const RECV_CAPACITY: usize = 65_536;

/// Per-runtime pending hostname-lookup quota.
const MAX_PENDING_DGRAM_LOOKUPS: usize = 64;
/// Process-wide backstop so many runtimes cannot pin the OS resolver
/// pool unboundedly (far above the per-runtime quota).
const MAX_PROCESS_DGRAM_LOOKUPS: usize = 512;
static PROCESS_LOOKUPS: LazyLock<Arc<AtomicUsize>> = LazyLock::new(Arc::default);

/// Keeps a native admission slot occupied until the work completes or is discarded.
pub struct Permit(Arc<AtomicUsize>);

impl Permit {
    fn acquire(
        count: &Arc<AtomicUsize>,
        limit: usize,
        error: DgramError,
    ) -> Result<Self, DgramError> {
        count
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < limit).then_some(n + 1)
            })
            .map_err(|_| error)?;
        Ok(Self(count.clone()))
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Admitted, socket-scoped lookup. The blocking job owns this through resolver exit.
pub struct Lookup {
    closed: Arc<AtomicBool>,
    permits: Vec<Permit>,
}

impl Lookup {
    /// Skips the OS resolver if the handle was already closed or reset.
    pub fn resolve(self, host: &str, ipv6: bool) -> Result<String, DgramError> {
        let (closed, _permits) = self.split_permit();
        Self::resolve_closed(&closed, host, ipv6)
    }

    /// Splits the admission permits from the closed flag so a caller can
    /// release resolver quota at its deadline while an abandoned blocking
    /// resolver keeps running against the (now permit-less) closed flag.
    pub fn split_permit(self) -> (Arc<AtomicBool>, Vec<Permit>) {
        (self.closed.clone(), self.permits)
    }

    /// Runs the blocking OS resolver unless `closed` is (or becomes) set.
    pub fn resolve_closed(
        closed: &AtomicBool,
        host: &str,
        ipv6: bool,
    ) -> Result<String, DgramError> {
        if closed.load(Ordering::Acquire) {
            return Err(DgramError::closed());
        }
        let result = (host, 0)
            .to_socket_addrs()
            .ok()
            .and_then(|mut addrs| addrs.find(|addr| addr.is_ipv6() == ipv6))
            .map(host_name)
            .ok_or_else(DgramError::lookup);
        if closed.load(Ordering::Acquire) {
            return Err(DgramError::closed());
        }
        result
    }

    #[cfg(test)]
    fn run(
        &self,
        resolve: impl FnOnce() -> Result<String, DgramError>,
    ) -> Result<String, DgramError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(DgramError::closed());
        }
        let result = resolve();
        if self.closed.load(Ordering::Acquire) {
            return Err(DgramError::closed());
        }
        result
    }
}

/// UDP error exposed by the engine adapters, without echoing host input.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct DgramError {
    /// Stable Node-style code.
    pub code: &'static str,
    /// Human-readable cause.
    pub message: &'static str,
}

impl DgramError {
    /// Creates a coded error.
    pub const fn new(code: &'static str, message: &'static str) -> Self {
        Self { code, message }
    }

    /// A native handle has been closed.
    pub const fn closed() -> Self {
        Self::new("EBADF", "UDP socket is closed")
    }

    /// The resolver yielded no address of the requested family.
    pub const fn lookup() -> Self {
        Self::new("ENOTFOUND", "No UDP address found for the requested family")
    }

    /// A numeric IP address is malformed or of the wrong family.
    pub const fn invalid_address() -> Self {
        Self::new("EINVAL", "Invalid UDP address or address family")
    }
}

#[cfg(unix)]
const OS_EMSGSIZE: i32 = rustix::io::Errno::MSGSIZE.raw_os_error();
#[cfg(unix)]
const OS_ENOBUFS: i32 = rustix::io::Errno::NOBUFS.raw_os_error();
#[cfg(windows)]
const OS_EMSGSIZE: i32 = 10040;
#[cfg(windows)]
const OS_ENOBUFS: i32 = 10055;
#[cfg(not(any(unix, windows)))]
const OS_EMSGSIZE: i32 = -1;
#[cfg(not(any(unix, windows)))]
const OS_ENOBUFS: i32 = -2;

impl From<io::Error> for DgramError {
    fn from(error: io::Error) -> Self {
        // `ErrorKind` has no EMSGSIZE/ENOBUFS distinction on some
        // platforms, so map the raw OS errno first (macOS `EMSGSIZE`
        // would otherwise fall through to EIO).
        let raw_code = match error.raw_os_error() {
            Some(OS_EMSGSIZE) => Some("EMSGSIZE"),
            Some(OS_ENOBUFS) => Some("ENOBUFS"),
            _ => None,
        };
        if let Some(code) = raw_code {
            return Self::new(code, "UDP socket operation failed");
        }
        let code = match error.kind() {
            ErrorKind::AddrInUse => "EADDRINUSE",
            ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
            ErrorKind::PermissionDenied => "EACCES",
            ErrorKind::ConnectionRefused => "ECONNREFUSED",
            ErrorKind::ConnectionReset => "ECONNRESET",
            ErrorKind::NetworkUnreachable => "ENETUNREACH",
            ErrorKind::HostUnreachable => "EHOSTUNREACH",
            ErrorKind::NotConnected => "ENOTCONN",
            ErrorKind::InvalidInput => "EINVAL",
            ErrorKind::Unsupported => "ENOTSUP",
            ErrorKind::OutOfMemory => "ENOBUFS",
            ErrorKind::WouldBlock => "EAGAIN",
            _ => "EIO",
        };
        Self::new(code, "UDP socket operation failed")
    }
}

#[cfg(windows)]
fn wildcard(ipv6: bool) -> SocketAddr {
    if ipv6 {
        SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    }
}

/// Parses a numeric address (including IPv6 numeric scope IDs), without DNS.
pub fn numeric_address(host: &str, port: u16) -> Option<SocketAddr> {
    if host.contains(':') {
        // SocketAddrV6 also accepts a numeric scope ID (e.g. fe80::1%2).
        format!("[{host}]:{port}").parse().ok()
    } else {
        host.parse::<Ipv4Addr>().ok().map(|ip| (ip, port).into())
    }
}

/// Parses and enforces the expected address family.
pub fn address(host: &str, port: u16, ipv6: bool) -> Result<SocketAddr, DgramError> {
    numeric_address(host, port)
        .filter(|addr| addr.is_ipv6() == ipv6)
        .ok_or_else(DgramError::invalid_address)
}

/// Formats the IP without the port, preserving any IPv6 scope ID.
pub fn host_name(addr: SocketAddr) -> String {
    match addr {
        SocketAddr::V6(v6) if v6.scope_id() != 0 => format!("{}%{}", v6.ip(), v6.scope_id()),
        _ => addr.ip().to_string(),
    }
}

/// Returns the address, Node family name, and port for JS.
pub fn address_parts(addr: SocketAddr) -> (String, &'static str, u16) {
    (
        host_name(addr),
        if addr.is_ipv6() { "IPv6" } else { "IPv4" },
        addr.port(),
    )
}

/// Applies pre-bind options and opens a nonblocking socket, returning its actual local address.
/// Zero buffer sizes leave the OS defaults in place.
pub fn bind(
    addr: SocketAddr,
    reuse_addr: bool,
    ipv6_only: bool,
    recv_buffer_size: u32,
    send_buffer_size: u32,
    reuse_port: bool,
) -> Result<(UdpSocket, SocketAddr), DgramError> {
    // Windows has no SO_REUSEPORT: fail explicitly with ENOTSUP like
    // Node instead of silently ignoring `reusePort`.
    #[cfg(not(unix))]
    if reuse_port {
        return Err(DgramError::new(
            "ENOTSUP",
            "reusePort is not supported on this platform",
        ));
    }
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    if reuse_addr {
        socket.set_reuse_address(true)?;
    }
    #[cfg(unix)]
    if reuse_port {
        socket.set_reuse_port(true)?;
    }
    if addr.is_ipv6() {
        socket.set_only_v6(ipv6_only)?;
    }
    if recv_buffer_size != 0 {
        socket.set_recv_buffer_size(recv_buffer_size as usize)?;
    }
    if send_buffer_size != 0 {
        socket.set_send_buffer_size(send_buffer_size as usize)?;
    }
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    let socket = UdpSocket::from(socket);
    let local = socket.local_addr()?;
    Ok((socket, local))
}

/// Clears the kernel UDP association, retaining the original bind.
pub fn disconnect(socket: &SockRef<'_>, local: SocketAddr) -> Result<(), DgramError> {
    #[cfg(unix)]
    if let Err(err) = rustix::net::connect_unspec(&**socket)
        && !(matches!(
            err,
            rustix::io::Errno::AFNOSUPPORT | rustix::io::Errno::INVAL
        ) && socket.peer_addr().is_err())
    {
        return Err(io::Error::from(err).into());
    }
    // Winsock documents reconnecting UDP with a zero address to clear the peer.
    #[cfg(windows)]
    socket.connect(&wildcard(local.is_ipv6()).into())?;
    #[cfg(not(any(unix, windows)))]
    return Err(DgramError::new(
        "ENOTSUP",
        "UDP disconnect is not supported",
    ));

    // Linux can release an ephemeral port on AF_UNSPEC; restore the bind.
    #[cfg(any(unix, windows))]
    {
        if socket
            .local_addr()?
            .as_socket()
            .is_some_and(|addr| addr.port() == 0)
        {
            socket.bind(&local.into())?;
        }
        Ok(())
    }
}

/// Rejects oversized datagrams rather than silently truncating them.
/// The cap is family-aware: IPv4 allows 65 507 bytes, IPv6 65 527.
pub fn check_payload(size: usize, ipv6: bool) -> Result<(), DgramError> {
    let (limit, message) = if ipv6 {
        (MAX_DGRAM_PAYLOAD_V6, "UDP datagram exceeds 65527 bytes")
    } else {
        (MAX_DGRAM_PAYLOAD, "UDP datagram exceeds 65507 bytes")
    };
    if size > limit {
        return Err(DgramError::new("EMSGSIZE", message));
    }
    Ok(())
}

/// Gets or sets a UDP socket option from the shared JS host contract.
pub fn socket_option(
    socket: &SockRef<'_>,
    ipv6: bool,
    option: &str,
    value: u32,
) -> Result<u32, DgramError> {
    match (option, ipv6) {
        ("broadcast", _) => socket.set_broadcast(value != 0)?,
        ("ttl", false) => socket.set_ttl_v4(value)?,
        ("ttl", true) => socket.set_unicast_hops_v6(value)?,
        ("multicastTTL", false) => socket.set_multicast_ttl_v4(value)?,
        ("multicastTTL", true) => socket.set_multicast_hops_v6(value)?,
        ("multicastLoopback", false) => socket.set_multicast_loop_v4(value != 0)?,
        ("multicastLoopback", true) => socket.set_multicast_loop_v6(value != 0)?,
        ("multicastInterface", false) => socket.set_multicast_if_v4(&Ipv4Addr::from(value))?,
        ("multicastInterface", true) => socket.set_multicast_if_v6(value)?,
        ("setRecvBufferSize", _) => socket.set_recv_buffer_size(value as usize)?,
        ("setSendBufferSize", _) => socket.set_send_buffer_size(value as usize)?,
        ("getRecvBufferSize", _) => return Ok(socket.recv_buffer_size()? as u32),
        ("getSendBufferSize", _) => return Ok(socket.send_buffer_size()? as u32),
        _ => return Err(DgramError::new("EINVAL", "Invalid UDP socket option")),
    }
    Ok(value)
}

/// Joins or leaves a multicast group. An empty interface uses the default.
pub fn membership(
    socket: &SockRef<'_>,
    ipv6: bool,
    group: &str,
    interface: &str,
    join: bool,
) -> Result<(), DgramError> {
    let group = address(group, 0, ipv6)?;
    if !group.ip().is_multicast() {
        return Err(DgramError::invalid_address());
    }
    match group {
        SocketAddr::V4(group) => {
            let interface = if interface.is_empty() {
                Ipv4Addr::UNSPECIFIED
            } else {
                interface
                    .parse()
                    .map_err(|_| DgramError::invalid_address())?
            };
            if join {
                socket.join_multicast_v4(group.ip(), &interface)?;
            } else {
                socket.leave_multicast_v4(group.ip(), &interface)?;
            }
        }
        SocketAddr::V6(group) => {
            let interface = if interface.is_empty() {
                group.scope_id()
            } else {
                interface
                    .parse::<u32>()
                    .ok()
                    .or_else(|| match numeric_address(interface, 0) {
                        Some(SocketAddr::V6(addr)) => Some(addr.scope_id()),
                        _ => None,
                    })
                    .ok_or_else(DgramError::invalid_address)?
            };
            if join {
                socket.join_multicast_v6(group.ip(), interface)?;
            } else {
                socket.leave_multicast_v6(group.ip(), interface)?;
            }
        }
    }
    Ok(())
}

fn multicast_interface_v6(interface: &str, group_scope: u32) -> Result<u32, DgramError> {
    if interface.is_empty() {
        return Ok(group_scope);
    }
    interface
        .parse::<u32>()
        .ok()
        .or_else(|| match numeric_address(interface, 0) {
            Some(SocketAddr::V6(addr)) => Some(addr.scope_id()),
            _ => None,
        })
        .ok_or_else(DgramError::invalid_address)
}

/// Joins or leaves a source-specific multicast group. Group and source
/// must both be numeric addresses of the socket's family; the group must
/// be multicast.
pub fn source_specific_membership(
    socket: &SockRef<'_>,
    ipv6: bool,
    group: &str,
    interface: &str,
    source: &str,
    join: bool,
) -> Result<(), DgramError> {
    let group = address(group, 0, ipv6)?;
    if !group.ip().is_multicast() {
        return Err(DgramError::invalid_address());
    }
    let source = address(source, 0, ipv6)?;
    match (group, source) {
        (SocketAddr::V4(group), SocketAddr::V4(source)) => {
            let interface = if interface.is_empty() {
                Ipv4Addr::UNSPECIFIED
            } else {
                interface
                    .parse()
                    .map_err(|_| DgramError::invalid_address())?
            };
            if join {
                socket.join_ssm_v4(source.ip(), group.ip(), &interface)?;
            } else {
                socket.leave_ssm_v4(source.ip(), group.ip(), &interface)?;
            }
        }
        (SocketAddr::V6(group), SocketAddr::V6(_source)) => {
            // socket2 exposes SSM only for IPv4; report ENOTSUP for IPv6
            // instead of silently joining the plain group.
            let _ = multicast_interface_v6(interface, group.scope_id())?;
            return Err(DgramError::new(
                "ENOTSUP",
                "Source-specific multicast is not supported for IPv6",
            ));
        }
        _ => return Err(DgramError::invalid_address()),
    }
    Ok(())
}

/// Engine transport and its original bound address.
pub struct Bound<T> {
    /// Nonblocking engine transport.
    pub socket: T,
    /// Address and actual port assigned at bind time.
    pub local: SocketAddr,
}

/// A logical UDP socket awaiting or holding a native bind.
pub struct Entry<T> {
    /// Whether the socket uses the IPv6 address family.
    pub ipv6: bool,
    /// Native socket, if the bind succeeded.
    pub bound: Option<Bound<T>>,
    closed: Arc<AtomicBool>,
    recv: Arc<AtomicUsize>,
    send: Arc<AtomicUsize>,
    /// Per-runtime lookup counter shared with sibling entries.
    lookups: Arc<AtomicUsize>,
}

impl<T> Entry<T> {
    /// Returns the transport or a coded error if the socket is unbound.
    pub fn bound(&self) -> Result<&Bound<T>, DgramError> {
        self.bound.as_ref().ok_or_else(|| {
            DgramError::new("ERR_SOCKET_DGRAM_NOT_RUNNING", "UDP socket is not bound")
        })
    }

    /// Reserves resolver capacity for this runtime (plus the process-wide
    /// backstop), including sockets closed while resolving.
    pub fn admit_lookup(&self) -> Result<Lookup, DgramError> {
        let mut permits = vec![Permit::acquire(
            &self.lookups,
            MAX_PENDING_DGRAM_LOOKUPS,
            DgramError::new("EAGAIN", "UDP resolver queue is full"),
        )?];
        permits.push(Permit::acquire(
            &PROCESS_LOOKUPS,
            MAX_PROCESS_DGRAM_LOOKUPS,
            DgramError::new("EAGAIN", "UDP resolver queue is full"),
        )?);
        Ok(Lookup {
            closed: self.closed.clone(),
            permits,
        })
    }

    /// Reserves the handle's single native receive slot.
    pub fn admit_recv(&self) -> Result<Permit, DgramError> {
        Permit::acquire(
            &self.recv,
            1,
            DgramError::new("ENOBUFS", "UDP receive already pending"),
        )
    }

    /// Reserves the handle's single native send slot; the facade queues additional sends.
    pub fn admit_send(&self) -> Result<Permit, DgramError> {
        Permit::acquire(
            &self.send,
            1,
            DgramError::new("ENOBUFS", "UDP send already pending"),
        )
    }
}

impl<T> Drop for Entry<T> {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

/// Runtime-owned table with a fixed handle limit and non-reused IDs.
pub struct SocketTable<T> {
    entries: HashMap<u32, Entry<T>>,
    next_id: u32,
    /// Per-runtime pending-lookup quota, shared by this table's entries
    /// (including entries whose handle was already removed).
    lookups: Arc<AtomicUsize>,
}

impl<T> Default for SocketTable<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            next_id: 0,
            lookups: Arc::default(),
        }
    }
}

impl<T> SocketTable<T> {
    /// Reserves an unbound handle, failing with `ERR_SOCKET_DGRAM_LIMIT`
    /// at capacity.
    pub fn create(&mut self, ipv6: bool) -> Result<u32, DgramError> {
        if self.entries.len() >= MAX_OPEN_DGRAM_SOCKETS {
            return Err(DgramError::new(
                "ERR_SOCKET_DGRAM_LIMIT",
                "Maximum of 512 UDP sockets reached",
            ));
        }
        self.next_id = self.next_id.checked_add(1).ok_or_else(|| {
            DgramError::new("ERR_SOCKET_DGRAM_LIMIT", "UDP socket handles exhausted")
        })?;
        self.entries.insert(
            self.next_id,
            Entry {
                ipv6,
                bound: None,
                closed: Arc::default(),
                recv: Arc::default(),
                send: Arc::default(),
                lookups: self.lookups.clone(),
            },
        );
        Ok(self.next_id)
    }

    /// Borrows an open handle or returns `EBADF`.
    pub fn get(&self, id: u32) -> Result<&Entry<T>, DgramError> {
        self.entries.get(&id).ok_or_else(DgramError::closed)
    }

    /// Mutably borrows an open handle or returns `EBADF`.
    pub fn get_mut(&mut self, id: u32) -> Result<&mut Entry<T>, DgramError> {
        self.entries.get_mut(&id).ok_or_else(DgramError::closed)
    }

    /// Releases the handle and its transport; repeated calls are harmless.
    pub fn remove(&mut self, id: u32) {
        self.entries.remove(&id);
    }

    /// Drops all transports without recycling any ID.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_quota_covers_closed_handles_until_jobs_exit() {
        let mut sockets = SocketTable::<()>::default();
        let mut jobs = Vec::new();
        for _ in 0..MAX_PENDING_DGRAM_LOOKUPS {
            let id = sockets.create(false).unwrap();
            jobs.push(sockets.get(id).unwrap().admit_lookup().unwrap());
            sockets.remove(id);
        }
        let id = sockets.create(false).unwrap();
        let entry = sockets.get(id).unwrap();
        assert_eq!(entry.admit_lookup().err().unwrap().code, "EAGAIN");

        let closed = jobs.pop().unwrap();
        assert_eq!(
            closed.run(|| panic!("closed lookup ran")).unwrap_err().code,
            "EBADF"
        );
        assert_eq!(entry.admit_lookup().err().unwrap().code, "EAGAIN");
        drop(closed);

        let reset = entry.admit_lookup().unwrap();
        sockets.clear();
        assert_eq!(
            reset.run(|| panic!("reset lookup ran")).unwrap_err().code,
            "EBADF"
        );
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn raw_os_error_maps_msgsize_and_nobufs_on_current_platform() {
        assert_eq!(
            DgramError::from(io::Error::from_raw_os_error(OS_EMSGSIZE)).code,
            "EMSGSIZE"
        );
        assert_eq!(
            DgramError::from(io::Error::from_raw_os_error(OS_ENOBUFS)).code,
            "ENOBUFS"
        );
    }

    #[test]
    fn reuse_port_is_explicitly_unsupported_off_unix() {
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let result = bind(addr, false, false, 0, 0, true);
        #[cfg(not(unix))]
        {
            assert_eq!(result.unwrap_err().code, "ENOTSUP");
        }
        #[cfg(unix)]
        {
            let (socket, _local) = result.unwrap();
            assert!(socket.local_addr().is_ok());
        }
    }

    #[test]
    fn io_slots_are_independent_per_handle_and_released_on_drop() {
        let mut sockets = SocketTable::<()>::default();
        let a = sockets.create(false).unwrap();
        let b = sockets.create(false).unwrap();
        let first = sockets.get(a).unwrap();
        let second = sockets.get(b).unwrap();
        let recv = first.admit_recv().unwrap();
        let send = first.admit_send().unwrap();
        assert_eq!(first.admit_recv().err().unwrap().code, "ENOBUFS");
        assert_eq!(first.admit_send().err().unwrap().code, "ENOBUFS");
        assert!(second.admit_recv().is_ok());
        assert!(second.admit_send().is_ok());
        drop((recv, send));
        assert!(first.admit_recv().is_ok());
        assert!(first.admit_send().is_ok());
    }
}
