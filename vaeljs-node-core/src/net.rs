//! IP classification, CIDR/`BlockList` containment, and RFC 1035 DNS wire-format
//! codec helpers backing `node:net` and `node:dns`.
//!
//! All parsers operate on bounded slices without `unsafe` code and reject
//! malformed inputs, compression-pointer cycles, and oversized record counts
//! without panicking.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::str::FromStr as _;
use std::sync::OnceLock;
use std::time::Duration;

use crate::error::NodeCoreError;

use serde::Serialize;
use sha1::Sha1;
use sha2::{Digest as _, Sha256, Sha512};

/// Encodes one DER certificate as a PEM certificate block.
pub fn certificate_der_to_pem(der: &[u8]) -> String {
    let b64 = crate::buffer::encode(der, crate::buffer::Encoding::Base64);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            pem.push_str(line);
            pem.push('\n');
        }
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

/// Returns the real Mozilla WebPKI root certificates as PEM blocks.
pub fn tls_root_certificates_pem() -> Vec<String> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .map(|cert| certificate_der_to_pem(cert.as_ref()))
        .collect()
}

/// Soft `RLIMIT_NOFILE` where the platform exposes it cheaply (Linux
/// `/proc/self/limits`); `0` when unknown.
fn soft_nofile_limit() -> u64 {
    #[cfg(target_os = "linux")]
    if let Ok(text) = std::fs::read_to_string("/proc/self/limits") {
        for line in text.lines() {
            if line.contains("Max open files") {
                let fields: Vec<&str> = line.split_whitespace().collect();
                // "Max open files 524288 524288 files"
                if let Some(soft) = fields.get(3).and_then(|value| value.parse::<u64>().ok()) {
                    return soft;
                }
            }
        }
    }
    0
}

/// Maximum simultaneously open net/TLS sockets per isolate.
///
/// Sized from the process soft file-descriptor limit (`soft / 4`, clamped to
/// `512..=1024`) so loopback-heavy deployments are not capped far below the
/// OS limit, while pending dials still reserve slots against it (NNET-01).
/// Platforms without a cheap limit probe keep the conservative 512 floor.
#[must_use]
pub fn max_open_sockets() -> usize {
    static CAP: OnceLock<usize> = OnceLock::new();
    *CAP.get_or_init(|| {
        let soft = soft_nofile_limit();
        if soft == 0 {
            512
        } else {
            (soft / 4).clamp(512, 1024) as usize
        }
    })
}

/// Maximum simultaneously open net/TLS listeners per isolate; derived from
/// [`max_open_sockets`] so listeners stay far cheaper than sockets.
#[must_use]
pub fn max_open_servers() -> usize {
    (max_open_sockets() / 8).clamp(64, 128)
}

/// Applies `SO_KEEPALIVE` (plus `TCP_KEEPIDLE` when `delay_ms > 0`) to a live
/// TCP socket owned by either engine. No-op on `wasm32`.
#[cfg(unix)]
pub fn tcp_set_keepalive<T: std::os::fd::AsFd>(
    socket: &T,
    enable: bool,
    delay_ms: u64,
) -> io::Result<()> {
    let sock = crate::dgram::socket_ref(socket);
    if !enable {
        return sock.set_keepalive(false);
    }
    let mut params = socket2::TcpKeepalive::new();
    if delay_ms > 0 {
        params = params.with_time(Duration::from_millis(delay_ms));
    }
    sock.set_tcp_keepalive(&params)
}

/// Windows counterpart of [`tcp_set_keepalive`] for Unix sockets.
#[cfg(windows)]
pub fn tcp_set_keepalive<T: std::os::windows::io::AsSocket>(
    socket: &T,
    enable: bool,
    delay_ms: u64,
) -> io::Result<()> {
    let sock = crate::dgram::socket_ref(socket);
    if !enable {
        return sock.set_keepalive(false);
    }
    let mut params = socket2::TcpKeepalive::new();
    if delay_ms > 0 {
        params = params.with_time(Duration::from_millis(delay_ms));
    }
    sock.set_tcp_keepalive(&params)
}

/// Keep-alive cannot be configured on non-OS targets; accepted as a no-op so
/// `setKeepAlive()` still records intent in JS.
#[cfg(not(any(unix, windows)))]
pub fn tcp_set_keepalive<T>(_: &T, _: bool, _: u64) -> io::Result<()> {
    Ok(())
}

/// Applies `TCP_NODELAY` to a live TCP socket (the `SockRef` form works for
/// both std and tokio sockets on Unix/Windows).
#[cfg(unix)]
pub fn tcp_set_nodelay<T: std::os::fd::AsFd>(socket: &T, nodelay: bool) -> io::Result<()> {
    crate::dgram::socket_ref(socket).set_tcp_nodelay(nodelay)
}

/// Applies `TCP_NODELAY`; see the Unix counterpart.
#[cfg(windows)]
pub fn tcp_set_nodelay<T: std::os::windows::io::AsSocket>(
    socket: &T,
    nodelay: bool,
) -> io::Result<()> {
    crate::dgram::socket_ref(socket).set_tcp_nodelay(nodelay)
}

/// `TCP_NODELAY` cannot be configured on non-OS targets.
#[cfg(not(any(unix, windows)))]
pub fn tcp_set_nodelay<T>(_: &T, _: bool) -> io::Result<()> {
    Ok(())
}

/// Reads back `SO_KEEPALIVE` for tests and diagnostics.
#[cfg(unix)]
pub fn tcp_keepalive_enabled<T: std::os::fd::AsFd>(socket: &T) -> io::Result<bool> {
    crate::dgram::socket_ref(socket).keepalive()
}

/// Reads back `SO_KEEPALIVE` for tests and diagnostics.
#[cfg(windows)]
pub fn tcp_keepalive_enabled<T: std::os::windows::io::AsSocket>(socket: &T) -> io::Result<bool> {
    crate::dgram::socket_ref(socket).keepalive()
}

/// Sets `SO_LINGER { on, 0 }` so closing the socket sends RST immediately
/// (`Socket.resetAndDestroy()` semantics).
#[cfg(unix)]
pub fn tcp_reset_linger<T: std::os::fd::AsFd>(socket: &T) -> io::Result<()> {
    crate::dgram::socket_ref(socket).set_linger(Some(Duration::ZERO))
}

/// Sets `SO_LINGER { on, 0 }`; see the Unix counterpart.
#[cfg(windows)]
pub fn tcp_reset_linger<T: std::os::windows::io::AsSocket>(socket: &T) -> io::Result<()> {
    crate::dgram::socket_ref(socket).set_linger(Some(Duration::ZERO))
}

/// Linger cannot be configured on non-OS targets.
#[cfg(not(any(unix, windows)))]
pub fn tcp_reset_linger<T>(_: &T) -> io::Result<()> {
    Ok(())
}

/// Binds and listens on `addr` with an explicit backlog and optional
/// `IPV6_V6ONLY` restriction, returning a blocking std listener that the
/// engines convert to their async/non-blocking form.
pub fn bind_tcp_listener(
    addr: SocketAddr,
    backlog: u32,
    ipv6_only: Option<bool>,
) -> io::Result<TcpListener> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use socket2::{Domain, Protocol, Socket, Type};
        let domain = if addr.is_ipv6() {
            Domain::IPV6
        } else {
            Domain::IPV4
        };
        let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
        if addr.is_ipv6() && ipv6_only.is_some() {
            socket.set_only_v6(ipv6_only.unwrap_or(false))?;
        }
        #[cfg(unix)]
        socket.set_reuse_address(true)?;
        socket.bind(&socket2::SockAddr::from(addr))?;
        let backlog = if backlog == 0 {
            128
        } else {
            backlog.clamp(1, 4096)
        };
        socket.listen(i32::try_from(backlog).unwrap_or(4096))?;
        Ok(TcpListener::from(socket))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (backlog, ipv6_only);
        TcpListener::bind(addr)
    }
}

/// Connects a blocking std TCP stream bound to `local` before connecting to
/// `remote` (the `localAddress`/`localPort` connect options), giving up after
/// `timeout` instead of pinning the calling blocking thread on the OS TCP
/// SYN retransmission timeout (~127 s). The V8 engine runs this on a blocking
/// task and converts the result; the Lite dial worker runs it inline.
pub fn connect_tcp_bound(
    local: SocketAddr,
    remote: SocketAddr,
    timeout: Duration,
) -> io::Result<TcpStream> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use socket2::{Domain, Protocol, Socket, Type};
        let domain = if remote.is_ipv6() {
            Domain::IPV6
        } else {
            Domain::IPV4
        };
        let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
        socket.bind(&socket2::SockAddr::from(local))?;
        socket.connect_timeout(&socket2::SockAddr::from(remote), timeout)?;
        Ok(TcpStream::from(socket))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = local;
        TcpStream::connect_timeout(&remote, timeout)
    }
}

/// Starts a nonblocking TCP connect bound to `local` (Lite DNS TCP
/// fallback state machine). An in-progress connect (WouldBlock /
/// EINPROGRESS) is success: the caller polls `tcp_connect_error` and
/// `peer_addr` until the attempt deadline. Immediate failures (bind,
/// refused on loopback) return `Err`.
pub fn connect_tcp_nonblocking(local: SocketAddr, remote: SocketAddr) -> io::Result<TcpStream> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use socket2::{Domain, Protocol, Socket, Type};
        let domain = if remote.is_ipv6() {
            Domain::IPV6
        } else {
            Domain::IPV4
        };
        let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
        socket.set_nonblocking(true)?;
        socket.bind(&socket2::SockAddr::from(local))?;
        match socket.connect(&socket2::SockAddr::from(remote)) {
            Ok(()) => Ok(TcpStream::from(socket)),
            Err(error) => {
                let in_progress = error.kind() == io::ErrorKind::WouldBlock
                    || matches!(error.raw_os_error(), Some(36 | 115 | 10035 | 10036));
                if in_progress {
                    Ok(TcpStream::from(socket))
                } else {
                    Err(error)
                }
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (local, remote);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonblocking TCP connect is unsupported on this target",
        ))
    }
}

/// Pending socket error for a nonblocking connect (`SO_ERROR`): `Ok(Some)`
/// means the connect failed, `Ok(None)` means still in progress or done.
pub fn tcp_connect_error(stream: &TcpStream) -> io::Result<Option<io::Error>> {
    #[cfg(any(unix, windows))]
    {
        socket2::SockRef::from(stream).take_error()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = stream;
        Ok(None)
    }
}

/// SHA-256 digest helper shared with the Lite TLS config-cache fingerprint
/// (Lite has no direct `sha2` dependency; this crate does).
pub fn sha256_digest(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Duplicates a live TCP socket handle (via `dup`) so engines can apply
/// socket options (keepalive/nodelay/linger) that are unreachable through
/// split async halves. The duplicate shares the same underlying socket.
#[cfg(unix)]
pub fn dup_tcp_handle<T: std::os::fd::AsFd>(socket: &T) -> io::Result<TcpStream> {
    let owned = socket.as_fd().try_clone_to_owned()?;
    Ok(TcpStream::from(owned))
}

/// Windows counterpart of [`dup_tcp_handle`].
#[cfg(windows)]
pub fn dup_tcp_handle<T: std::os::windows::io::AsSocket>(socket: &T) -> io::Result<TcpStream> {
    let owned = socket.as_socket().try_clone_to_owned()?;
    Ok(TcpStream::from(owned))
}

/// Socket handles cannot be duplicated on non-OS targets.
#[cfg(not(any(unix, windows)))]
pub fn dup_tcp_handle<T>(_: &T) -> io::Result<TcpStream> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "socket duplication unsupported",
    ))
}

/// `(st_dev, st_ino)` of the socket file at `path`, for inode-safe stale
/// Unix-socket cleanup on listener close. Uses `symlink_metadata` and
/// requires an actual socket file, so a symlink swapped in at `path` (which
/// `std::fs::metadata` would follow) is never mistaken for our socket.
#[cfg(unix)]
pub fn unix_socket_inode(path: &str) -> Option<(u64, u64)> {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_socket() {
        return None;
    }
    Some((meta.dev(), meta.ino()))
}

/// Applies `mode` to the Unix socket at `path` only when `symlink_metadata`
/// shows a real socket file whose `(dev, ino)` still equals `expected`
/// (captured via symlink_metadata at bind time): symlinks and swapped-in files
/// are rejected before the path-based chmod, and the inode is re-verified
/// afterwards. (Linux ignores `fchmod` on socket fds, hence path chmod
/// guarded by the fd-captured inode.)
#[cfg(unix)]
pub fn chmod_unix_socket_if_same(path: &str, mode: u32, expected: Option<(u64, u64)>) -> bool {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_socket() {
        return false;
    }
    let inode = (meta.dev(), meta.ino());
    if expected.is_some_and(|exp| inode != exp) {
        return false;
    }
    if std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).is_err() {
        return false;
    }
    unix_socket_inode(path).is_some_and(|now| expected.is_none_or(|exp| now == exp))
}

/// Unlinks `path` only when it still refers to the socket file captured at
/// bind time (`expected`); a replaced path is left untouched. No-op off Unix.
#[cfg(unix)]
pub fn unlink_unix_socket_if_same(path: &str, expected: Option<(u64, u64)>) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    if unix_socket_inode(path) != Some(expected) {
        return false;
    }
    std::fs::remove_file(path).is_ok()
}

/// Non-Unix stub for [`unlink_unix_socket_if_same`].
#[cfg(not(unix))]
pub fn unlink_unix_socket_if_same(_path: &str, _expected: Option<(u64, u64)>) -> bool {
    false
}

/// HMAC-SHA-256 (RFC 2104) built on the shared `sha2` implementation.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    for byte in &key_block {
        inner.update([byte ^ 0x36]);
    }
    inner.update(message);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    for byte in &key_block {
        outer.update([byte ^ 0x5c]);
    }
    outer.update(inner_digest);
    outer.finalize().into()
}

/// AES-128-CBC encryption with PKCS#7 padding (RFC 5077 ticket keys).
pub fn aes128_cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    use aes::cipher::{BlockCipherEncrypt as _, KeyInit as _};
    type Aes128 = aes::Aes128;
    let Ok(cipher) = Aes128::new_from_slice(key) else {
        return Vec::new();
    };
    let pad_len = 16 - (data.len() % 16);
    let mut padded: Vec<u8> = Vec::with_capacity(data.len() + pad_len);
    padded.extend_from_slice(data);
    padded.extend(std::iter::repeat_n(pad_len as u8, pad_len));
    let mut out = Vec::with_capacity(padded.len());
    let mut block = [0u8; 16];
    let mut prev = *iv;
    for chunk in padded.chunks(16) {
        block.copy_from_slice(chunk);
        for i in 0..16 {
            block[i] ^= prev[i];
        }
        let mut encrypted = aes::Block::default();
        encrypted.copy_from_slice(&block);
        cipher.encrypt_block(&mut encrypted);
        out.extend_from_slice(&encrypted);
        prev.copy_from_slice(&encrypted);
    }
    out
}

/// AES-128-CBC decryption with PKCS#7 padding validation.
pub fn aes128_cbc_decrypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::{BlockCipherDecrypt as _, KeyInit as _};
    use subtle::ConstantTimeEq as _;
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return None;
    }
    type Aes128 = aes::Aes128;
    let Ok(cipher) = Aes128::new_from_slice(key) else {
        return None;
    };
    let mut out = Vec::with_capacity(data.len());
    let mut prev = *iv;
    for chunk in data.chunks(16) {
        let mut block = aes::Block::default();
        block.copy_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        for i in 0..16 {
            out.push(block[i] ^ prev[i]);
        }
        prev.copy_from_slice(chunk);
    }
    let pad_len = *out.last()? as usize;
    if pad_len == 0 || pad_len > 16 || pad_len > out.len() {
        return None;
    }
    let pad_start = out.len() - pad_len;
    let expected = vec![pad_len as u8; pad_len];
    if out[pad_start..].ct_eq(&expected[..]).unwrap_u8() != 1 {
        return None;
    }
    out.truncate(pad_start);
    Some(out)
}

/// Encrypts one RFC 5077 session ticket under a 48-byte OpenSSL ticket key:
/// `key_name(16) | iv(16) | AES-128-CBC(state) | HMAC-SHA256(32)`.
pub fn rfc5077_encrypt_ticket(ticket_key: &[u8], plaintext: &[u8]) -> Option<Vec<u8>> {
    if ticket_key.len() != 48 {
        return None;
    }
    let mut iv = [0u8; 16];
    getrandom::fill(&mut iv).ok()?;
    let aes_key: [u8; 16] = ticket_key[16..32].try_into().ok()?;
    let ciphertext = aes128_cbc_encrypt(&aes_key, &iv, plaintext);
    let mut ticket = Vec::with_capacity(16 + 16 + ciphertext.len() + 32);
    ticket.extend_from_slice(&ticket_key[0..16]);
    ticket.extend_from_slice(&iv);
    ticket.extend_from_slice(&ciphertext);
    let mac = hmac_sha256(&ticket_key[32..48], &ticket);
    ticket.extend_from_slice(&mac);
    Some(ticket)
}

/// Decrypts and authenticates one RFC 5077 ticket produced by
/// [`rfc5077_encrypt_ticket`]; `None` for any malformed/forged input.
pub fn rfc5077_decrypt_ticket(ticket_key: &[u8], ticket: &[u8]) -> Option<Vec<u8>> {
    use subtle::ConstantTimeEq as _;
    if ticket_key.len() != 48 || ticket.len() < 16 + 16 + 16 + 32 {
        return None;
    }
    if ticket[0..16].ct_eq(&ticket_key[0..16]).unwrap_u8() != 1 {
        return None;
    }
    let (body, mac) = ticket.split_at(ticket.len() - 32);
    let expected = hmac_sha256(&ticket_key[32..48], body);
    if mac.ct_eq(&expected[..]).unwrap_u8() != 1 {
        return None;
    }
    let iv: [u8; 16] = ticket[16..32].try_into().ok()?;
    let aes_key: [u8; 16] = ticket_key[16..32].try_into().ok()?;
    aes128_cbc_decrypt(&aes_key, &iv, &ticket[32..ticket.len() - 32])
}

/// Snapshot of the local and peer endpoints of a TCP socket.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketAddressInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    local_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_family: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_family: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auto_select_family_attempted_addresses: Option<Vec<String>>,
}

impl SocketAddressInfo {
    /// Missing endpoints are omitted from the serialized snapshot.
    pub fn new(local: Option<SocketAddr>, peer: Option<SocketAddr>) -> Self {
        Self {
            local_address: local.map(|a| a.ip().to_string()),
            local_port: local.map(|a| a.port()),
            local_family: local.map(family_name),
            remote_address: peer.map(|a| a.ip().to_string()),
            remote_port: peer.map(|a| a.port()),
            remote_family: peer.map(family_name),
            auto_select_family_attempted_addresses: None,
        }
    }

    /// Attaches the Happy Eyeballs attempted-endpoint list (`ip:port` strings,
    /// in start order) recorded by a connect that used auto-selection.
    pub fn with_attempted_addresses(mut self, attempted: Vec<String>) -> Self {
        if !attempted.is_empty() {
            self.auto_select_family_attempted_addresses = Some(attempted);
        }
        self
    }

    /// Takes the numeric peer IP, when the socket had a peer endpoint.
    pub fn into_remote_address(self) -> Option<String> {
        self.remote_address
    }
}

/// Address and actual bound port of a TCP server.
#[derive(Clone, Debug, Serialize)]
pub struct ServerAddressInfo {
    address: String,
    family: &'static str,
    port: u16,
}

impl From<SocketAddr> for ServerAddressInfo {
    fn from(addr: SocketAddr) -> Self {
        Self {
            address: addr.ip().to_string(),
            family: family_name(addr),
            port: addr.port(),
        }
    }
}

fn family_name(addr: SocketAddr) -> &'static str {
    if addr.is_ipv4() { "IPv4" } else { "IPv6" }
}

/// One system-resolver DNS lookup result in Node's shape.
#[derive(Serialize)]
pub struct DnsLookupEntry {
    address: String,
    family: u8,
}

/// Filters and deduplicates system-resolver results, preserving their order.
/// A family of zero requests both families.
pub fn dns_lookup_rows(
    addrs: impl IntoIterator<Item = SocketAddr>,
    family: u8,
) -> Vec<DnsLookupEntry> {
    dns_lookup_rows_hints(addrs, family, 0)
}

/// Like [`dns_lookup_rows`], honouring `getaddrinfo` hint flags.
///
/// `V4MAPPED` (8) synthesizes IPv4-mapped IPv6 entries (`::ffff:a.b.c.d`)
/// for IPv4 results so a `family: 6, hints: V4MAPPED` lookup yields mapped
/// addresses instead of nothing. `ADDRCONFIG` (32) and `ALL` (16) do not
/// change filtering here: results already contain both families whenever
/// the OS resolver returns them, and interface-configuration probing is
/// left to the OS resolver that produced `addrs`.
pub fn dns_lookup_rows_hints(
    addrs: impl IntoIterator<Item = SocketAddr>,
    family: u8,
    hints: u32,
) -> Vec<DnsLookupEntry> {
    let mut rows = Vec::<DnsLookupEntry>::new();
    let push = |rows: &mut Vec<DnsLookupEntry>, address: String, fam: u8| {
        if !rows.iter().any(|row| row.address == address) {
            rows.push(DnsLookupEntry {
                address,
                family: fam,
            });
        }
    };
    let mut v4_addresses: Vec<String> = Vec::new();
    for addr in addrs {
        let fam = if addr.is_ipv4() { 4 } else { 6 };
        let address = addr.ip().to_string();
        if fam == 4 {
            v4_addresses.push(address.clone());
        }
        push(&mut rows, address, fam);
    }
    if hints & 8 != 0 {
        for address in v4_addresses {
            push(&mut rows, format!("::ffff:{address}"), 6);
        }
    }
    if family != 0 {
        rows.retain(|row| row.family == family);
    }
    rows
}

/// Maximum DNS servers honoured per resolver (both engines enforce the
/// same cap so `setServers` behaves identically on V8 and Lite).
pub const MAX_DNS_SERVERS: usize = 16;

/// Cached `/etc/resolv.conf` server list, re-read only when the file's
/// mtime or size changes. Calling this on the JS thread is then a stat
/// plus a clone in the common case instead of a fresh file read.
pub fn system_dns_servers_cached() -> Vec<String> {
    #[cfg(windows)]
    {
        Vec::new()
    }
    #[cfg(not(windows))]
    {
        use std::sync::Mutex as StdMutex;
        use std::time::SystemTime;
        type ResolvCache = StdMutex<Option<(Option<SystemTime>, u64, Vec<String>)>>;
        static CACHE: OnceLock<ResolvCache> = OnceLock::new();
        let cache = CACHE.get_or_init(|| StdMutex::new(None));
        let meta = std::fs::metadata("/etc/resolv.conf").ok();
        let stamp = (
            meta.as_ref().and_then(|m| m.modified().ok()),
            meta.as_ref().map_or(0, |m| m.len()),
        );
        if let Ok(guard) = cache.lock()
            && let Some((cached_stamp, cached_len, servers)) = &*guard
            && *cached_stamp == stamp.0
            && *cached_len == stamp.1
        {
            return servers.clone();
        }
        let servers = read_resolv_conf_servers_uncached();
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((stamp.0, stamp.1, servers.clone()));
        }
        servers
    }
}

#[cfg(not(windows))]
fn read_resolv_conf_servers_uncached() -> Vec<String> {
    use std::io::Read as _;
    let Ok(file) = std::fs::File::open("/etc/resolv.conf") else {
        return vec!["127.0.0.1".to_owned()];
    };
    let mut bytes = Vec::new();
    if file.take(16 * 1024).read_to_end(&mut bytes).is_err() {
        return vec!["127.0.0.1".to_owned()];
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return vec!["127.0.0.1".to_owned()];
    };
    let mut servers = Vec::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if let Some(rest) = trimmed.strip_prefix("nameserver") {
            let ip_str = rest.trim();
            if ip_str.parse::<IpAddr>().is_ok() {
                servers.push(ip_str.to_owned());
                if servers.len() >= MAX_DNS_SERVERS {
                    break;
                }
            }
        }
    }
    if servers.is_empty() {
        servers.push("127.0.0.1".to_owned());
    }
    servers
}

fn read_der_tlv(slice: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let &tag = slice.first()?;
    let &len_b = slice.get(1)?;
    let (len, hdr_len) = if len_b < 0x80 {
        (usize::from(len_b), 2usize)
    } else {
        let count = usize::from(len_b & 0x7f);
        if count == 0 || count > 4 || slice.len() < 2 + count {
            return None;
        }
        let mut len = 0usize;
        for &b in &slice[2..2 + count] {
            len = (len << 8) | usize::from(b);
        }
        (len, 2 + count)
    };
    let end = hdr_len.checked_add(len)?;
    if end > slice.len() {
        return None;
    }
    Some((tag, &slice[hdr_len..end], &slice[end..]))
}

fn decode_oid(bytes: &[u8]) -> Option<String> {
    let mut parts: Vec<u64> = Vec::new();
    let mut value: u64 = 0;
    let mut started = false;
    for &byte in bytes {
        value = (value << 7) | u64::from(byte & 0x7f);
        started = true;
        if byte & 0x80 == 0 {
            parts.push(value);
            value = 0;
            started = false;
        }
    }
    if started || parts.is_empty() {
        return None;
    }
    let first = parts[0];
    let mut dotted = format!("{}.{}", first / 40, first % 40);
    for part in &parts[1..] {
        dotted.push('.');
        dotted.push_str(&part.to_string());
    }
    Some(dotted)
}

fn dn_attribute_name(oid: &str) -> String {
    match oid {
        "2.5.4.3" => "CN".to_owned(),
        "2.5.4.4" => "SN".to_owned(),
        "2.5.4.5" => "serialNumber".to_owned(),
        "2.5.4.6" => "C".to_owned(),
        "2.5.4.7" => "L".to_owned(),
        "2.5.4.8" => "ST".to_owned(),
        "2.5.4.9" => "street".to_owned(),
        "2.5.4.10" => "O".to_owned(),
        "2.5.4.11" => "OU".to_owned(),
        "2.5.4.12" => "title".to_owned(),
        "2.5.4.41" => "name".to_owned(),
        "2.5.4.42" => "GN".to_owned(),
        "2.5.4.43" => "initials".to_owned(),
        "2.5.4.65" => "pseudonym".to_owned(),
        "2.5.4.97" => "organizationIdentifier".to_owned(),
        "1.2.840.113549.1.9.1" => "emailAddress".to_owned(),
        "0.9.2342.19200300.100.1.25" => "DC".to_owned(),
        "0.9.2342.19200300.100.1.1" => "UID".to_owned(),
        other => other.to_owned(),
    }
}

fn decode_der_string(tag: u8, bytes: &[u8]) -> Option<String> {
    match tag {
        0x0c | 0x13 | 0x16 | 0x12 | 0x14 | 0x15 | 0x1a => {
            let text = std::str::from_utf8(bytes).ok()?;
            if text.contains('\0') {
                None
            } else {
                Some(text.to_owned())
            }
        }
        0x1e => {
            // BMPString: UTF-16BE.
            if !bytes.len().is_multiple_of(2) {
                return None;
            }
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair))
                .collect();
            String::from_utf16(&units)
                .ok()
                .filter(|text| !text.contains('\0'))
        }
        _ => None,
    }
}

/// Parses an X.500 Name into Node-style short attribute names. Repeated
/// attributes become arrays, mirroring Node's peer-certificate shape.
fn extract_dn_from_name(name_der: &[u8]) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    let mut cur = name_der;
    while !cur.is_empty() {
        let Some((tag, rdn_body, rest)) = read_der_tlv(cur) else {
            break;
        };
        cur = rest;
        if tag != 0x31 {
            continue;
        }
        let mut inner = rdn_body;
        while !inner.is_empty() {
            let Some((t2, attr_body, r2)) = read_der_tlv(inner) else {
                break;
            };
            inner = r2;
            if t2 != 0x30 {
                continue;
            }
            let Some((oid_tag, oid_val, after_oid)) = read_der_tlv(attr_body) else {
                continue;
            };
            if oid_tag != 0x06 {
                continue;
            }
            let Some(oid) = decode_oid(oid_val) else {
                continue;
            };
            let Some((value_tag, value_bytes, _)) = read_der_tlv(after_oid) else {
                continue;
            };
            let Some(value) = decode_der_string(value_tag, value_bytes) else {
                continue;
            };
            let key = dn_attribute_name(&oid);
            match out.get_mut(&key) {
                None => {
                    out.insert(key, serde_json::Value::String(value));
                }
                Some(serde_json::Value::String(existing)) => {
                    let previous = std::mem::take(existing);
                    out.insert(key, serde_json::json!([previous, value]));
                }
                Some(serde_json::Value::Array(list)) => list.push(serde_json::Value::String(value)),
                Some(_) => {}
            }
        }
    }
    out
}

fn escape_san_commas(text: &str) -> String {
    text.replace('\\', "\\\\").replace(',', "\\,")
}

fn extract_san_from_extensions(ext_seq: &[u8]) -> Vec<String> {
    // OID 2.5.29.17 (subjectAltName) = [0x55, 0x1d, 0x11]
    let mut out = Vec::new();
    let mut cur = ext_seq;
    while let Some((tag, ext_body, rest)) = read_der_tlv(cur) {
        cur = rest;
        if tag != 0x30 {
            continue;
        }
        let Some((oid_tag, oid_val, mut after_oid)) = read_der_tlv(ext_body) else {
            continue;
        };
        if oid_tag != 0x06 || oid_val != [0x55, 0x1d, 0x11] {
            continue;
        }
        // Optional BOOLEAN critical flag before OCTET STRING
        if let Some((t, _, r)) = read_der_tlv(after_oid)
            && t == 0x01
        {
            after_oid = r;
        }
        let Some((oct_tag, oct_body, _)) = read_der_tlv(after_oid) else {
            continue;
        };
        if oct_tag != 0x04 {
            continue;
        }
        let Some((seq_tag, mut san_seq, _)) = read_der_tlv(oct_body) else {
            continue;
        };
        if seq_tag != 0x30 {
            continue;
        }
        while let Some((gtag, gval, grest)) = read_der_tlv(san_seq) {
            san_seq = grest;
            match gtag {
                0x82 => {
                    if let Ok(dns) = std::str::from_utf8(gval)
                        && !dns.contains('\0')
                    {
                        out.push(format!("DNS:{}", escape_san_commas(dns)));
                    }
                }
                0x87 => {
                    if gval.len() == 4 {
                        let ip = std::net::Ipv4Addr::new(gval[0], gval[1], gval[2], gval[3]);
                        out.push(format!("IP Address:{ip}"));
                    } else if gval.len() == 16 {
                        let mut octs = [0u8; 16];
                        octs.copy_from_slice(gval);
                        let ip = std::net::Ipv6Addr::from(octs);
                        out.push(format!("IP Address:{ip}"));
                    }
                }
                0x81 => {
                    if let Ok(mail) = std::str::from_utf8(gval)
                        && !mail.contains('\0')
                    {
                        out.push(format!("email:{}", escape_san_commas(mail)));
                    }
                }
                0x86 => {
                    if let Ok(uri) = std::str::from_utf8(gval)
                        && !uri.contains('\0')
                    {
                        out.push(format!("URI:{}", escape_san_commas(uri)));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn extract_info_access_from_extensions(
    ext_seq: &[u8],
) -> serde_json::Map<String, serde_json::Value> {
    // OID 1.3.6.1.5.5.7.1.1 (authorityInfoAccess)
    let mut out = serde_json::Map::new();
    let mut cur = ext_seq;
    while let Some((tag, ext_body, rest)) = read_der_tlv(cur) {
        cur = rest;
        if tag != 0x30 {
            continue;
        }
        let Some((oid_tag, oid_val, mut after_oid)) = read_der_tlv(ext_body) else {
            continue;
        };
        if oid_tag != 0x06 || oid_val != [0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x01, 0x01] {
            continue;
        }
        if let Some((t, _, r)) = read_der_tlv(after_oid)
            && t == 0x01
        {
            after_oid = r;
        }
        let Some((oct_tag, oct_body, _)) = read_der_tlv(after_oid) else {
            continue;
        };
        if oct_tag != 0x04 {
            continue;
        }
        let Some((seq_tag, mut descriptions, _)) = read_der_tlv(oct_body) else {
            continue;
        };
        if seq_tag != 0x30 {
            continue;
        }
        while let Some((desc_tag, desc_body, desc_rest)) = read_der_tlv(descriptions) {
            descriptions = desc_rest;
            if desc_tag != 0x30 {
                continue;
            }
            let Some((method_tag, method_val, after_method)) = read_der_tlv(desc_body) else {
                continue;
            };
            if method_tag != 0x06 {
                continue;
            }
            let Some((loc_tag, loc_val, _)) = read_der_tlv(after_method) else {
                continue;
            };
            if loc_tag != 0x86 {
                continue;
            }
            let Ok(uri) = std::str::from_utf8(loc_val) else {
                continue;
            };
            let method = decode_oid(method_val).unwrap_or_default();
            let key = match method.as_str() {
                "1.3.6.1.5.5.7.48.1" => "OCSP",
                "1.3.6.1.5.5.7.48.2" => "caIssuers",
                other => other,
            };
            match out.get_mut(key) {
                None => {
                    out.insert(key.to_owned(), serde_json::json!([uri]));
                }
                Some(serde_json::Value::Array(list)) => {
                    list.push(serde_json::Value::String(uri.to_owned()));
                }
                Some(_) => {}
            }
        }
    }
    out
}

fn days_from_civil(years: i64, month: u32, day: u32) -> i64 {
    let adjusted_years = if month <= 2 { years - 1 } else { years };
    let era = if adjusted_years >= 0 {
        adjusted_years
    } else {
        adjusted_years - 399
    } / 400;
    let yoe = adjusted_years - era * 400;
    let mp = i64::from((month + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let doe = (shifted - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let years = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { years + 1 } else { years }, month, day)
}

fn format_certificate_time(tag: u8, bytes: &[u8]) -> Option<String> {
    // A remote peer controls these bytes: every slice below is taken only
    // after ASCII/digit/length validation (or via `.get()`), so a crafted
    // non-ASCII zone offset (e.g. `+aéa`) can never split a UTF-8 char.
    let text = std::str::from_utf8(bytes).ok()?;
    let digits_end = text.find(['Z', '+', '-']).unwrap_or(text.len());
    let digits = text.get(..digits_end)?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    fn digits_at(text: &str, range: std::ops::Range<usize>) -> Option<i64> {
        text.get(range)?.parse::<i64>().ok()
    }
    let (mut years, rest) = if tag == 0x18 {
        // GeneralizedTime: YYYYMMDDHHMMSS
        if digits.len() < 14 {
            return None;
        }
        (digits_at(digits, 0..4)?, digits.get(4..)?)
    } else {
        // UTCTime: YYMMDDHHMMSS (seconds optional in older certs)
        if digits.len() < 10 {
            return None;
        }
        let short_year: i64 = digits_at(digits, 0..2)?;
        let full_year = if short_year >= 50 {
            1900 + short_year
        } else {
            2000 + short_year
        };
        (full_year, digits.get(2..)?)
    };
    let month: u32 = u32::try_from(digits_at(rest, 0..2)?).ok()?;
    let day: u32 = u32::try_from(digits_at(rest, 2..4)?).ok()?;
    let hour: i64 = digits_at(rest, 4..6)?;
    let minute: i64 = digits_at(rest, 6..8)?;
    let second: i64 = if rest.len() >= 10 {
        digits_at(rest, 8..10).unwrap_or(0)
    } else {
        0
    };
    // Convert a numeric zone offset to UTC.
    let mut total_minutes = days_from_civil(years, month, day) * 1440 + hour * 60 + minute;
    let zone = text.get(digits_end..)?;
    if let Some(offset) = zone.strip_prefix('+').or_else(|| zone.strip_prefix('-')) {
        // Reject the whole timestamp unless the first four offset bytes are
        // ASCII digits; slicing a multi-byte char would panic otherwise.
        if offset.len() < 4
            || !offset.is_ascii()
            || !offset.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        {
            return None;
        }
        let off_hours: i64 = digits_at(offset, 0..2)?;
        let off_minutes: i64 = digits_at(offset, 2..4)?;
        let sign: i64 = if zone.starts_with('+') { -1 } else { 1 };
        total_minutes += sign * (off_hours * 60 + off_minutes);
    }
    let days = total_minutes.div_euclid(1440);
    let minutes_of_day = total_minutes.rem_euclid(1440);
    let (year, month, day) = civil_from_days(days);
    years = year;
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month_name = months.get(month.saturating_sub(1) as usize).copied()?;
    Some(format!(
        "{month_name} {day:2} {:02}:{:02}:{:02} {years} GMT",
        minutes_of_day / 60,
        minutes_of_day % 60,
        second
    ))
}

fn colon_hex(digest: &[u8]) -> String {
    digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Extracts display metadata; certificate verification is the caller's responsibility.
///
/// Emits the Node peer-certificate shape: full subject/issuer DNs,
/// `subjectaltname`, `infoAccess`, validity, serial number, SHA-1/SHA-256/
/// SHA-512 fingerprints, and the raw DER bytes (as a number array that the
/// JS facade converts to a `Uint8Array`).
pub fn extract_peer_cert_metadata(der: &[u8]) -> serde_json::Value {
    if der.len() > 1024 * 1024 {
        return serde_json::Value::Null;
    }
    let fingerprint = colon_hex(&Sha1::digest(der));
    let fingerprint256 = colon_hex(&Sha256::digest(der));
    let fingerprint512 = colon_hex(&Sha512::digest(der));

    let mut san_list = Vec::new();
    let mut info_access = serde_json::Map::new();
    let mut issuer_dn = serde_json::Map::new();
    let mut subject_dn = serde_json::Map::new();
    let mut serial_number: Option<String> = None;
    let mut valid_from: Option<String> = None;
    let mut valid_to: Option<String> = None;

    if let Some((0x30, cert_body, _)) = read_der_tlv(der)
        && let Some((0x30, mut tbs, _)) = read_der_tlv(cert_body)
    {
        // Optional [0] version
        if let Some((0xa0, _, r)) = read_der_tlv(tbs) {
            tbs = r;
        }
        // serialNumber
        if let Some((serial_tag, serial_bytes, r1)) = read_der_tlv(tbs)
            && serial_tag == 0x02
        {
            let mut serial = serial_bytes;
            while serial.len() > 1 && serial[0] == 0 {
                serial = &serial[1..];
            }
            serial_number = Some(
                serial
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(""),
            );
            // signature, issuer, validity, subject, ...
            if let Some((_, _, r2)) = read_der_tlv(r1)
                && let Some((0x30, iss_body, r3)) = read_der_tlv(r2)
            {
                issuer_dn = extract_dn_from_name(iss_body);
                if let Some((0x30, validity_body, _r4)) = read_der_tlv(r3) {
                    let mut validity = validity_body;
                    if let Some((from_tag, from_bytes, vr)) = read_der_tlv(validity) {
                        valid_from = format_certificate_time(from_tag, from_bytes);
                        validity = vr;
                    }
                    if let Some((to_tag, to_bytes, _)) = read_der_tlv(validity) {
                        valid_to = format_certificate_time(to_tag, to_bytes);
                    }
                }
                if let Some((_, _, r4)) = read_der_tlv(r3)
                    && let Some((0x30, subj_body, mut tail)) = read_der_tlv(r4)
                {
                    subject_dn = extract_dn_from_name(subj_body);
                    while let Some((t, body, r)) = read_der_tlv(tail) {
                        tail = r;
                        if t == 0xa3
                            && let Some((0x30, ext_seq, _)) = read_der_tlv(body)
                        {
                            san_list = extract_san_from_extensions(ext_seq);
                            info_access = extract_info_access_from_extensions(ext_seq);
                        }
                    }
                }
            }
        }
    }

    let mut obj = serde_json::Map::new();
    if !subject_dn.is_empty() {
        obj.insert("subject".to_owned(), serde_json::Value::Object(subject_dn));
    }
    if !issuer_dn.is_empty() {
        obj.insert("issuer".to_owned(), serde_json::Value::Object(issuer_dn));
    }
    if let Some(serial) = serial_number {
        obj.insert("serialNumber".to_owned(), serde_json::Value::String(serial));
    }
    if let Some(from) = valid_from {
        obj.insert("valid_from".to_owned(), serde_json::Value::String(from));
    }
    if let Some(to) = valid_to {
        obj.insert("valid_to".to_owned(), serde_json::Value::String(to));
    }
    if !san_list.is_empty() {
        obj.insert(
            "subjectaltname".to_owned(),
            serde_json::Value::String(san_list.join(", ")),
        );
    }
    if !info_access.is_empty() {
        obj.insert(
            "infoAccess".to_owned(),
            serde_json::Value::Object(info_access),
        );
    }
    obj.insert(
        "fingerprint".to_owned(),
        serde_json::Value::String(fingerprint),
    );
    obj.insert(
        "fingerprint256".to_owned(),
        serde_json::Value::String(fingerprint256),
    );
    obj.insert(
        "fingerprint512".to_owned(),
        serde_json::Value::String(fingerprint512),
    );
    obj.insert(
        "raw".to_owned(),
        serde_json::Value::Array(
            der.iter()
                .map(|b| serde_json::Value::Number(serde_json::Number::from(*b)))
                .collect(),
        ),
    );
    serde_json::Value::Object(obj)
}

/// Extracts metadata for every certificate in a presented peer chain, leaf
/// first. Used for `getPeerCertificate(true)` issuer-chain reconstruction.
pub fn extract_peer_cert_chain_metadata(chain: &[Vec<u8>]) -> Vec<serde_json::Value> {
    chain
        .iter()
        .map(|der| extract_peer_cert_metadata(der))
        .collect()
}

/// Converts one decoded DNS record to the Node DNS result shape.
pub fn dns_data_to_json(
    data: DnsRecordData,
    ttl: u32,
    include_type: bool,
) -> Option<serde_json::Value> {
    match data {
        DnsRecordData::A(ip) => {
            if include_type {
                Some(serde_json::json!({ "type": "A", "address": ip.to_string(), "ttl": ttl }))
            } else {
                Some(serde_json::json!({ "address": ip.to_string(), "ttl": ttl }))
            }
        }
        DnsRecordData::Aaaa(ip) => {
            if include_type {
                Some(serde_json::json!({ "type": "AAAA", "address": ip.to_string(), "ttl": ttl }))
            } else {
                Some(serde_json::json!({ "address": ip.to_string(), "ttl": ttl }))
            }
        }
        DnsRecordData::Cname(v) => {
            if include_type {
                Some(serde_json::json!({ "type": "CNAME", "value": v }))
            } else {
                Some(serde_json::Value::String(v))
            }
        }
        DnsRecordData::Ns(v) => {
            if include_type {
                Some(serde_json::json!({ "type": "NS", "value": v }))
            } else {
                Some(serde_json::Value::String(v))
            }
        }
        DnsRecordData::Ptr(v) => {
            if include_type {
                Some(serde_json::json!({ "type": "PTR", "value": v }))
            } else {
                Some(serde_json::Value::String(v))
            }
        }
        DnsRecordData::Mx {
            preference,
            exchange,
        } => {
            // Node v26 always carries `type: "MX"` on `resolveMx` results,
            // not only on `resolveAny` results.
            let _ = include_type;
            Some(serde_json::json!({ "type": "MX", "priority": preference, "exchange": exchange }))
        }
        DnsRecordData::Caa {
            critical,
            tag,
            value,
        } => {
            // Node shape: `{ critical: <flag byte>, type: "CAA", [tag]: value }`
            // where the dynamic key is the CAA tag (`issue`, `issuewild`, ...).
            // RFC 8659 §4.1.1: the tag is 1-15 ASCII alphanumerics. Tags
            // equal to `critical` or `type` (case-insensitive) are refused
            // as dynamic keys so an untrusted packet can never overwrite
            // the fixed fields (defense in depth beside `parse_rdata`).
            let mut obj = serde_json::Map::new();
            obj.insert(
                "critical".to_owned(),
                serde_json::Value::Number(critical.into()),
            );
            obj.insert("type".to_owned(), serde_json::json!("CAA"));
            let tag_is_valid_content = !tag.is_empty()
                && tag.len() <= 15
                && tag.bytes().all(|b| b.is_ascii_alphanumeric());
            if tag_is_valid_content
                && !tag.eq_ignore_ascii_case("critical")
                && !tag.eq_ignore_ascii_case("type")
            {
                obj.insert(tag, serde_json::Value::String(value));
            }
            Some(serde_json::Value::Object(obj))
        }
        DnsRecordData::Tlsa {
            cert_usage,
            selector,
            matching_type,
            data,
        } => {
            // Node shape: `{ certUsage, selector, match, data }` with `data`
            // as an ArrayBuffer; over JSON it travels as a hex string (a
            // 65 535-byte RDATA costs ~131 KiB, inside the 256 KiB Lite
            // response budget) and `dns.js` materializes the ArrayBuffer.
            let _ = include_type;
            let mut hex = String::with_capacity(data.len() * 2);
            for byte in data {
                hex.push_str(&format!("{byte:02x}"));
            }
            Some(serde_json::json!({
                "certUsage": cert_usage,
                "selector": selector,
                "match": matching_type,
                "data": hex,
            }))
        }
        DnsRecordData::Txt(chunks) => {
            let entries: Vec<String> = chunks
                .into_iter()
                .map(|c| String::from_utf8_lossy(&c).into_owned())
                .collect();
            if include_type {
                Some(serde_json::json!({ "type": "TXT", "entries": entries }))
            } else {
                Some(serde_json::Value::Array(
                    entries.into_iter().map(serde_json::Value::String).collect(),
                ))
            }
        }
        DnsRecordData::Soa {
            mname,
            rname,
            serial,
            refresh,
            retry,
            expire,
            minimum,
        } => {
            let mut obj = serde_json::json!({
                "nsname": mname,
                "hostmaster": rname,
                "serial": serial,
                "refresh": refresh,
                "retry": retry,
                "expire": expire,
                "minttl": minimum,
            });
            if include_type && let Some(m) = obj.as_object_mut() {
                m.insert("type".to_owned(), serde_json::json!("SOA"));
            }
            Some(obj)
        }
        DnsRecordData::Srv {
            priority,
            weight,
            port,
            target,
        } => {
            // Node v26 always carries `type: "SRV"` on `resolveSrv` results.
            let _ = include_type;
            Some(
                serde_json::json!({ "type": "SRV", "priority": priority, "weight": weight, "port": port, "name": target }),
            )
        }
        DnsRecordData::Naptr {
            order,
            preference,
            flags,
            service,
            regexp,
            replacement,
        } => {
            let mut obj = serde_json::json!({
                "order": order,
                "preference": preference,
                "flags": flags,
                "service": service,
                "regexp": regexp,
                "replacement": replacement,
            });
            if include_type && let Some(m) = obj.as_object_mut() {
                m.insert("type".to_owned(), serde_json::json!("NAPTR"));
            }
            Some(obj)
        }
        DnsRecordData::Other { .. } => None,
    }
}

/// Converts a parsed response's answer section to the Node result values
/// for `rrtype`, shared by both engines so V8 and Lite shape results
/// identically.
///
/// Filtering follows Node/c-ares:
/// - only `IN`-class records are returned (a `CHAOS`-class answer yields
///   no values);
/// - for a specific qtype only records of that type are returned, so a
///   `CNAME` in an `A` answer never leaks into `resolve4` results;
/// - for `ANY` every recognized `IN` record is returned with `type`.
///
/// Empty-result semantics mirror Node probes: `ANY` over a packet with
/// answers-but-no-IN-records yields `[]`, a specific query whose answer
/// contains an `IN` `CNAME` (chain followed, no terminal record) yields
/// `[]`, and everything else empty yields `ENODATA`.
pub fn dns_answers_to_json(
    response: DnsResponse,
    rrtype: DnsRecordType,
) -> Result<Vec<serde_json::Value>, &'static str> {
    let is_any = rrtype == DnsRecordType::Any;
    let had_answers = !response.answers.is_empty();
    let has_in_cname = response
        .answers
        .iter()
        .any(|rr| rr.class == DNS_CLASS_IN && rr.rtype == DnsRecordType::Cname.as_u16());
    let values: Vec<serde_json::Value> = response
        .answers
        .into_iter()
        .filter(|rr| rr.class == DNS_CLASS_IN)
        .filter(|rr| is_any || rr.rtype == rrtype.as_u16())
        .filter_map(|rr| dns_data_to_json(rr.data, rr.ttl, is_any))
        .collect();
    if !values.is_empty() || (is_any && had_answers) || has_in_cname {
        Ok(values)
    } else {
        Err("ENODATA")
    }
}

/// Portable hostname and service lookup result for `node:dns`.
#[derive(Serialize)]
pub struct DnsServiceEntry {
    hostname: String,
    service: String,
}

/// Service-name table from the OS services database (`/etc/services`, or
/// `%SystemRoot%\System32\drivers\etc\services` on Windows), parsed once
/// and cached. Falls back to a small built-in table when the file is
/// unavailable (e.g. wasm32), so well-known ports still resolve.
fn service_name_table() -> &'static std::collections::HashMap<u16, String> {
    static TABLE: OnceLock<std::collections::HashMap<u16, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table: std::collections::HashMap<u16, String> = [
            (21, "ftp"),
            (22, "ssh"),
            (25, "smtp"),
            (53, "domain"),
            (80, "http"),
            (110, "pop3"),
            (143, "imap"),
            (443, "https"),
            (3306, "mysql"),
            (5432, "postgresql"),
            (6379, "redis"),
        ]
        .into_iter()
        .map(|(port, name)| (port, name.to_owned()))
        .collect();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = services_database_path();
            if let Ok(text) = std::fs::read_to_string(path) {
                for line in text.lines() {
                    // Format: `name port/proto aliases... # comment`
                    let line = line.split('#').next().unwrap_or("");
                    let mut fields = line.split_whitespace();
                    let (Some(name), Some(port_proto)) = (fields.next(), fields.next()) else {
                        continue;
                    };
                    let Some((port_text, _proto)) = port_proto.split_once('/') else {
                        continue;
                    };
                    if let Ok(port) = port_text.parse::<u16>() {
                        // The services file lists the canonical name first;
                        // keep the first entry seen for a port.
                        table.entry(port).or_insert_with(|| name.to_owned());
                    }
                }
            }
        }
        table
    })
}

#[cfg(windows)]
fn services_database_path() -> String {
    match std::env::var("SystemRoot") {
        Ok(root) if !root.is_empty() => {
            format!(r"{root}\System32\drivers\etc\services")
        }
        _ => r"C:\Windows\System32\drivers\etc\services".to_owned(),
    }
}

#[cfg(all(not(windows), not(target_arch = "wasm32")))]
fn services_database_path() -> &'static str {
    "/etc/services"
}

/// Maps loopback to `localhost`, other IPs to their numeric spelling, and
/// ports to service names from the OS services database (with a built-in
/// fallback table). This portable mapping does not perform PTR lookups:
/// non-loopback addresses are returned in numeric form, unlike Node's
/// `getnameinfo` reverse resolution.
pub fn dns_service(ip: IpAddr, port: u16) -> DnsServiceEntry {
    let service = service_name_table()
        .get(&port)
        .cloned()
        .unwrap_or_else(|| port.to_string());
    let hostname = if ip.is_loopback() {
        "localhost".to_owned()
    } else {
        ip.to_string()
    };
    DnsServiceEntry { hostname, service }
}

/// Maximum length in bytes of a single DNS label per RFC 1035.
pub const DNS_MAX_LABEL_LEN: usize = 63;

/// Maximum total length in bytes of a domain name (excluding the trailing root dot).
pub const DNS_MAX_NAME_LEN: usize = 253;

/// Maximum number of DNS compression-pointer jumps permitted while decoding one name.
pub const DNS_MAX_POINTER_JUMPS: usize = 16;

/// Maximum total resource records permitted in a single DNS response packet.
pub const DNS_MAX_RR_COUNT: usize = 512;

/// Maximum length in bytes of a single DNS character-string (e.g., TXT/NAPTR).
const DNS_MAX_CHAR_STRING_LEN: usize = 255;

/// DNS class IN (Internet).
const DNS_CLASS_IN: u16 = 1;

/// Supported DNS resource record types for [`build_dns_query`] and [`parse_dns_response`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[repr(u16)]
pub enum DnsRecordType {
    /// IPv4 address (`A`, 1).
    A = 1,
    /// Authoritative name server (`NS`, 2).
    Ns = 2,
    /// Canonical name alias (`CNAME`, 5).
    Cname = 5,
    /// Start of authority (`SOA`, 6).
    Soa = 6,
    /// Domain name pointer (`PTR`, 12).
    Ptr = 12,
    /// Mail exchange (`MX`, 15).
    Mx = 15,
    /// Text strings (`TXT`, 16).
    Txt = 16,
    /// IPv6 address (`AAAA`, 28).
    Aaaa = 28,
    /// Service locator (`SRV`, 33).
    Srv = 33,
    /// Naming authority pointer (`NAPTR`, 35).
    Naptr = 35,
    /// TLS certificate association (`TLSA`, 52).
    Tlsa = 52,
    /// Certification authority authorization (`CAA`, 257).
    Caa = 257,
    /// Any record (`ANY`, 255).
    Any = 255,
}

impl DnsRecordType {
    /// Returns the 16-bit wire-format QTYPE/TYPE code.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

impl TryFrom<u16> for DnsRecordType {
    type Error = NodeCoreError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::A),
            2 => Ok(Self::Ns),
            5 => Ok(Self::Cname),
            6 => Ok(Self::Soa),
            12 => Ok(Self::Ptr),
            15 => Ok(Self::Mx),
            16 => Ok(Self::Txt),
            28 => Ok(Self::Aaaa),
            33 => Ok(Self::Srv),
            35 => Ok(Self::Naptr),
            52 => Ok(Self::Tlsa),
            257 => Ok(Self::Caa),
            255 => Ok(Self::Any),
            _ => Err(NodeCoreError::InvalidInput {
                reason: "unsupported DNS record type",
            }),
        }
    }
}

/// Decoded payload of a DNS resource record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DnsRecordData {
    /// IPv4 address (`A`).
    A(Ipv4Addr),
    /// IPv6 address (`AAAA`).
    Aaaa(Ipv6Addr),
    /// Name server hostname (`NS`).
    Ns(String),
    /// Canonical alias hostname (`CNAME`).
    Cname(String),
    /// Pointer target hostname (`PTR`).
    Ptr(String),
    /// Mail exchange priority and target (`MX`).
    Mx {
        /// Preference value (lower is higher priority).
        preference: u16,
        /// Mail exchange domain name.
        exchange: String,
    },
    /// One or more character-string chunks (`TXT`).
    Txt(Vec<Vec<u8>>),
    /// Start of zone authority (`SOA`).
    Soa {
        /// Primary master name server.
        mname: String,
        /// Responsible mailbox domain name.
        rname: String,
        /// Zone serial number.
        serial: u32,
        /// Refresh interval in seconds.
        refresh: u32,
        /// Retry interval in seconds.
        retry: u32,
        /// Expiration limit in seconds.
        expire: u32,
        /// Minimum TTL in seconds.
        minimum: u32,
    },
    /// Service location record (`SRV`).
    Srv {
        /// Priority (lower is higher priority).
        priority: u16,
        /// Relative weight for same-priority records.
        weight: u16,
        /// Target TCP/UDP port.
        port: u16,
        /// Target host name.
        target: String,
    },
    /// Naming authority pointer (`NAPTR`).
    Naptr {
        /// Order field.
        order: u16,
        /// Preference field.
        preference: u16,
        /// Flags character-string.
        flags: String,
        /// Service character-string.
        service: String,
        /// Regular expression substitution character-string.
        regexp: String,
        /// Replacement domain name.
        replacement: String,
    },
    /// Certification Authority Authorization (`CAA`): flag byte, tag
    /// (`issue`, `issuewild`, `iodef`, ...), and ASCII value.
    Caa {
        /// Issuer-critical flag byte (128 = critical).
        critical: u8,
        /// Property tag string.
        tag: String,
        /// Property value string.
        value: String,
    },
    /// TLS certificate association (`TLSA`).
    Tlsa {
        /// Certificate usage selector (`certUsage`).
        cert_usage: u8,
        /// Selector (`selector`).
        selector: u8,
        /// Matching type (`match`).
        matching_type: u8,
        /// Certificate association data bytes.
        data: Vec<u8>,
    },
    /// Uninterpreted or auxiliary record type encountered in the packet.
    Other {
        /// Wire-format RR TYPE.
        rtype: u16,
        /// Raw RDATA bytes.
        rdata: Vec<u8>,
    },
}

/// Single decoded DNS resource record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DnsRecord {
    /// Owner domain name.
    pub name: String,
    /// Wire-format RR TYPE.
    pub rtype: u16,
    /// Wire-format RR CLASS.
    pub class: u16,
    /// Time-to-live in seconds.
    pub ttl: u32,
    /// Decoded RR payload.
    pub data: DnsRecordData,
}

/// Decoded DNS response message returned by [`parse_dns_response`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DnsResponse {
    /// Transaction identifier matching the query.
    pub id: u16,
    /// Response code (`0` = NOERROR, `3` = NXDOMAIN, etc.).
    pub rcode: u8,
    /// Authoritative answer (`AA`) flag.
    pub authoritative: bool,
    /// Truncation (`TC`) flag.
    pub truncated: bool,
    /// Recursion available (`RA`) flag.
    pub recursion_available: bool,
    /// Decoded Answer section records.
    pub answers: Vec<DnsRecord>,
    /// Decoded Authority section records.
    pub authorities: Vec<DnsRecord>,
    /// Decoded Additional section records.
    pub additionals: Vec<DnsRecord>,
}

/// Returns `4` if `input` is a valid IPv4 address, `6` if valid IPv6, or `0` otherwise.
///
/// Rejects leading/trailing whitespace, ports, brackets, leading-zero octets,
/// and IPv6 zone identifiers (e.g. `%eth0`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::net::is_ip;
///
/// assert_eq!(is_ip("127.0.0.1"), 4);
/// assert_eq!(is_ip("::1"), 6);
/// assert_eq!(is_ip("127.0.0.1:80"), 0);
/// assert_eq!(is_ip("fe80::1%eth0"), 0);
/// ```
#[must_use]
pub fn is_ip(input: &str) -> u8 {
    if is_ipv4(input) {
        4
    } else if is_ipv6(input) {
        6
    } else {
        0
    }
}

/// Returns `true` if `input` is a strictly valid IPv4 address string.
#[must_use]
pub fn is_ipv4(input: &str) -> bool {
    parse_ipv4(input).is_some()
}

/// Returns `true` if `input` is a strictly valid IPv6 address string.
#[must_use]
pub fn is_ipv6(input: &str) -> bool {
    parse_ipv6(input).is_some()
}

/// Strictly parses an IPv4 address without whitespace, ports, or leading zeros.
#[must_use]
pub fn parse_ipv4(input: &str) -> Option<Ipv4Addr> {
    if input.is_empty() || !input.is_ascii() {
        return None;
    }
    Ipv4Addr::from_str(input).ok()
}

/// Strictly parses an IPv6 address without whitespace, brackets, ports, or zone IDs.
#[must_use]
pub fn parse_ipv6(input: &str) -> Option<Ipv6Addr> {
    if input.is_empty() || !input.is_ascii() {
        return None;
    }
    Ipv6Addr::from_str(input).ok()
}

/// Strictly parses either an IPv4 or IPv6 address.
#[must_use]
pub fn parse_ip(input: &str) -> Option<IpAddr> {
    if let Some(v4) = parse_ipv4(input) {
        Some(IpAddr::V4(v4))
    } else {
        parse_ipv6(input).map(IpAddr::V6)
    }
}

/// Returns `true` when `ip` falls inside the IPv4 CIDR `network / prefix`.
///
/// Returns [`NodeCoreError::InvalidInput`] if `prefix > 32`.
pub fn ipv4_in_subnet(ip: Ipv4Addr, network: Ipv4Addr, prefix: u8) -> Result<bool, NodeCoreError> {
    if prefix > 32 {
        return Err(NodeCoreError::InvalidInput {
            reason: "IPv4 CIDR prefix length must be in 0..=32",
        });
    }
    if prefix == 0 {
        return Ok(true);
    }
    let mask = u32::MAX << (32 - u32::from(prefix));
    Ok((u32::from(ip) & mask) == (u32::from(network) & mask))
}

/// Returns `true` when `ip` falls inside the IPv6 CIDR `network / prefix`.
///
/// Returns [`NodeCoreError::InvalidInput`] if `prefix > 128`.
pub fn ipv6_in_subnet(ip: Ipv6Addr, network: Ipv6Addr, prefix: u8) -> Result<bool, NodeCoreError> {
    if prefix > 128 {
        return Err(NodeCoreError::InvalidInput {
            reason: "IPv6 CIDR prefix length must be in 0..=128",
        });
    }
    if prefix == 0 {
        return Ok(true);
    }
    let mask = u128::MAX << (128 - u32::from(prefix));
    Ok((u128::from(ip) & mask) == (u128::from(network) & mask))
}

/// Checks CIDR subnet containment for an arbitrary [`IpAddr`].
///
/// Validates `prefix` against `network`'s address family (`<= 32` for IPv4,
/// `<= 128` for IPv6). Family-strict, matching Node `BlockList`: an address
/// whose family differs from the network's — including IPv4-mapped IPv6 —
/// never matches.
pub fn ip_in_subnet(ip: IpAddr, network: IpAddr, prefix: u8) -> Result<bool, NodeCoreError> {
    match (ip, network) {
        (IpAddr::V4(a), IpAddr::V4(n)) => ipv4_in_subnet(a, n, prefix),
        (IpAddr::V6(a), IpAddr::V6(n)) => ipv6_in_subnet(a, n, prefix),
        (_, IpAddr::V4(n)) => {
            ipv4_in_subnet(n, n, prefix)?;
            Ok(false)
        }
        (_, IpAddr::V6(n)) => {
            ipv6_in_subnet(n, n, prefix)?;
            Ok(false)
        }
    }
}

/// Returns `true` when `ip` is inclusively within `[start, end]`.
///
/// Returns [`NodeCoreError::InvalidInput`] if `start > end`.
pub fn ipv4_in_range(ip: Ipv4Addr, start: Ipv4Addr, end: Ipv4Addr) -> Result<bool, NodeCoreError> {
    if start > end {
        return Err(NodeCoreError::InvalidInput {
            reason: "IPv4 range start must not exceed range end",
        });
    }
    Ok(ip >= start && ip <= end)
}

/// Returns `true` when `ip` is inclusively within `[start, end]`.
///
/// Returns [`NodeCoreError::InvalidInput`] if `start > end`.
pub fn ipv6_in_range(ip: Ipv6Addr, start: Ipv6Addr, end: Ipv6Addr) -> Result<bool, NodeCoreError> {
    if start > end {
        return Err(NodeCoreError::InvalidInput {
            reason: "IPv6 range start must not exceed range end",
        });
    }
    Ok(ip >= start && ip <= end)
}

/// Checks inclusive IP range containment for [`IpAddr`] values.
///
/// Validates that `start` and `end` share the same address family and satisfy
/// `start <= end`. Family-strict like Node `BlockList`: an `ip` from the
/// other family (including IPv4-mapped IPv6) never matches.
pub fn ip_in_range(ip: IpAddr, start: IpAddr, end: IpAddr) -> Result<bool, NodeCoreError> {
    match (start, end) {
        (IpAddr::V4(s), IpAddr::V4(e)) => {
            if s > e {
                return Err(NodeCoreError::InvalidInput {
                    reason: "IPv4 range start must not exceed range end",
                });
            }
            match ip {
                IpAddr::V4(a) => Ok(a >= s && a <= e),
                IpAddr::V6(_) => Ok(false),
            }
        }
        (IpAddr::V6(s), IpAddr::V6(e)) => {
            if s > e {
                return Err(NodeCoreError::InvalidInput {
                    reason: "IPv6 range start must not exceed range end",
                });
            }
            match ip {
                IpAddr::V6(a) => Ok(a >= s && a <= e),
                IpAddr::V4(_) => Ok(false),
            }
        }
        _ => Err(NodeCoreError::InvalidInput {
            reason: "IP range start and end must share the same address family",
        }),
    }
}

/// Builds an RFC 1035 DNS wire-format query packet for `(id, qname, qtype)`.
///
/// Validates that `qtype` is one of the supported record types, that every label
/// in `qname` is at most [`DNS_MAX_LABEL_LEN`] (63) bytes, and that the total
/// domain name length does not exceed [`DNS_MAX_NAME_LEN`] (253) bytes.
pub fn build_dns_query(id: u16, qname: &str, qtype: u16) -> Result<Vec<u8>, NodeCoreError> {
    let _ = DnsRecordType::try_from(qtype)?;
    let encoded_name = encode_dns_name(qname)?;

    let mut packet = Vec::with_capacity(12 + encoded_name.len() + 4);
    packet.extend_from_slice(&id.to_be_bytes());
    // Standard query, RD=1 (0x0100)
    packet.extend_from_slice(&0x0100u16.to_be_bytes());
    // QDCOUNT=1, ANCOUNT=0, NSCOUNT=0, ARCOUNT=0
    packet.extend_from_slice(&1u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&encoded_name);
    packet.extend_from_slice(&qtype.to_be_bytes());
    packet.extend_from_slice(&DNS_CLASS_IN.to_be_bytes());
    Ok(packet)
}

fn encode_dns_name(qname: &str) -> Result<Vec<u8>, NodeCoreError> {
    if qname.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS domain name must not be empty",
        });
    }
    if qname == "." {
        return Ok(vec![0]);
    }

    let trimmed = qname.strip_suffix('.').unwrap_or(qname);
    if trimmed.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS domain name must not contain empty labels",
        });
    }
    if trimmed.len() > DNS_MAX_NAME_LEN {
        return Err(NodeCoreError::InputTooLarge {
            limit: DNS_MAX_NAME_LEN,
            actual: Some(trimmed.len()),
        });
    }

    let mut out = Vec::with_capacity(trimmed.len() + 2);
    for label in trimmed.split('.') {
        if label.is_empty() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS domain name must not contain empty labels",
            });
        }
        if label.len() > DNS_MAX_LABEL_LEN {
            return Err(NodeCoreError::InputTooLarge {
                limit: DNS_MAX_LABEL_LEN,
                actual: Some(label.len()),
            });
        }
        if !label.bytes().all(|b| b.is_ascii() && b > 0x20 && b != 0x7f) {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS label contains invalid or non-ASCII bytes",
            });
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(out)
}

/// Parses an RFC 1035 DNS wire-format response packet, enforcing strict bounds,
/// compression-pointer cycle protection (`MAX_POINTER_JUMPS = 16`, backward-only
/// targets), and bounded RR counts (`<= 512`).
pub fn parse_dns_response(
    packet: &[u8],
    expected_id: u16,
    qtype: u16,
) -> Result<DnsResponse, NodeCoreError> {
    parse_dns_response_inner(packet, expected_id, qtype, None)
}

/// Parses an RFC 1035 DNS wire-format response packet and additionally verifies
/// that `qdcount == 1` echoes the expected `(qname, qtype)` and `QCLASS = IN`.
pub fn parse_dns_response_checked(
    packet: &[u8],
    expected_id: u16,
    expected_name: &str,
    qtype: u16,
) -> Result<DnsResponse, NodeCoreError> {
    parse_dns_response_inner(packet, expected_id, qtype, Some(expected_name))
}

fn parse_dns_response_inner(
    packet: &[u8],
    expected_id: u16,
    qtype: u16,
    expected_name: Option<&str>,
) -> Result<DnsResponse, NodeCoreError> {
    let _ = DnsRecordType::try_from(qtype)?;
    if packet.len() < 12 {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS response packet is shorter than 12-byte header",
        });
    }

    let id = read_u16(packet, 0)?;
    if id != expected_id {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS response transaction ID does not match query",
        });
    }

    let flags = read_u16(packet, 2)?;
    if (flags & 0x8000) == 0 {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS packet does not have the response (QR) bit set",
        });
    }

    let qdcount = usize::from(read_u16(packet, 4)?);
    let ancount = usize::from(read_u16(packet, 6)?);
    let nscount = usize::from(read_u16(packet, 8)?);
    let arcount = usize::from(read_u16(packet, 10)?);

    let total_rr = ancount.saturating_add(nscount).saturating_add(arcount);
    if total_rr > DNS_MAX_RR_COUNT {
        return Err(NodeCoreError::InputTooLarge {
            limit: DNS_MAX_RR_COUNT,
            actual: Some(total_rr),
        });
    }
    if qdcount > DNS_MAX_RR_COUNT {
        return Err(NodeCoreError::InputTooLarge {
            limit: DNS_MAX_RR_COUNT,
            actual: Some(qdcount),
        });
    }
    if expected_name.is_some() && qdcount != 1 {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS response question count does not match query",
        });
    }

    let mut offset = 12usize;
    for q_idx in 0..qdcount {
        let (qname, next) = decode_dns_name(packet, offset)?;
        offset = next.checked_add(4).ok_or(NodeCoreError::InvalidInput {
            reason: "DNS question section overflows packet",
        })?;
        if offset > packet.len() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS question section is truncated",
            });
        }
        if q_idx == 0
            && let Some(exp_name) = expected_name
        {
            let expected_trimmed = exp_name.trim_end_matches('.');
            let actual_trimmed = qname.trim_end_matches('.');
            if !actual_trimmed.eq_ignore_ascii_case(expected_trimmed) {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS response question name does not match query",
                });
            }
            let resp_qtype = read_u16(packet, next)?;
            let resp_qclass = read_u16(packet, next + 2)?;
            if resp_qtype != qtype || resp_qclass != 1 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS response question type or class does not match query",
                });
            }
        }
    }

    let answers = parse_rr_section(packet, &mut offset, ancount)?;
    let authorities = parse_rr_section(packet, &mut offset, nscount)?;
    let additionals = parse_rr_section(packet, &mut offset, arcount)?;

    Ok(DnsResponse {
        id,
        rcode: (flags & 0x000f) as u8,
        authoritative: (flags & 0x0400) != 0,
        truncated: (flags & 0x0200) != 0,
        recursion_available: (flags & 0x0080) != 0,
        answers,
        authorities,
        additionals,
    })
}

fn parse_rr_section(
    packet: &[u8],
    offset: &mut usize,
    count: usize,
) -> Result<Vec<DnsRecord>, NodeCoreError> {
    let mut records = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        let (name, after_name) = decode_dns_name(packet, *offset)?;
        let header_end = after_name
            .checked_add(10)
            .ok_or(NodeCoreError::InvalidInput {
                reason: "DNS resource record header overflows packet",
            })?;
        if header_end > packet.len() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS resource record header is truncated",
            });
        }

        let rtype = read_u16(packet, after_name)?;
        let class = read_u16(packet, after_name + 2)?;
        let ttl = read_u32(packet, after_name + 4)?;
        let rdlength = usize::from(read_u16(packet, after_name + 8)?);

        let rdata_start = header_end;
        let rdata_end = rdata_start
            .checked_add(rdlength)
            .ok_or(NodeCoreError::InvalidInput {
                reason: "DNS RDATA length overflows packet",
            })?;
        if rdata_end > packet.len() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS RDATA is truncated",
            });
        }

        let data = parse_rdata(packet, rtype, rdata_start, rdata_end)?;
        *offset = rdata_end;
        records.push(DnsRecord {
            name,
            rtype,
            class,
            ttl,
            data,
        });
    }
    Ok(records)
}

fn parse_rdata(
    packet: &[u8],
    rtype: u16,
    start: usize,
    end: usize,
) -> Result<DnsRecordData, NodeCoreError> {
    let rdata = &packet[start..end];
    match rtype {
        1 => {
            if rdata.len() != 4 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS A record must be exactly 4 bytes",
                });
            }
            Ok(DnsRecordData::A(Ipv4Addr::new(
                rdata[0], rdata[1], rdata[2], rdata[3],
            )))
        }
        28 => {
            if rdata.len() != 16 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS AAAA record must be exactly 16 bytes",
                });
            }
            let octets: [u8; 16] = rdata.try_into().map_err(|_| NodeCoreError::InvalidInput {
                reason: "DNS AAAA record must be exactly 16 bytes",
            })?;
            Ok(DnsRecordData::Aaaa(Ipv6Addr::from(octets)))
        }
        2 | 5 | 12 => {
            let (target, next) = decode_dns_name(packet, start)?;
            if next != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS name RDATA contains trailing bytes",
                });
            }
            Ok(match rtype {
                2 => DnsRecordData::Ns(target),
                5 => DnsRecordData::Cname(target),
                _ => DnsRecordData::Ptr(target),
            })
        }
        15 => {
            if rdata.len() < 3 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS MX record is truncated",
                });
            }
            let preference = read_u16(packet, start)?;
            let (exchange, next) = decode_dns_name(packet, start + 2)?;
            if next != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS MX record contains trailing bytes",
                });
            }
            Ok(DnsRecordData::Mx {
                preference,
                exchange,
            })
        }
        16 => {
            let mut chunks = Vec::new();
            let mut pos = 0usize;
            while pos < rdata.len() {
                let len = usize::from(rdata[pos]);
                pos += 1;
                if pos + len > rdata.len() {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "DNS TXT character-string is truncated",
                    });
                }
                chunks.push(rdata[pos..pos + len].to_vec());
                pos += len;
            }
            Ok(DnsRecordData::Txt(chunks))
        }
        6 => {
            let (mname, after_mname) = decode_dns_name(packet, start)?;
            if after_mname > end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS SOA mname exceeds RDATA bounds",
                });
            }
            let (rname, after_rname) = decode_dns_name(packet, after_mname)?;
            if after_rname + 20 != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS SOA record has invalid fixed-field length",
                });
            }
            let serial = read_u32(packet, after_rname)?;
            let refresh = read_u32(packet, after_rname + 4)?;
            let retry = read_u32(packet, after_rname + 8)?;
            let expire = read_u32(packet, after_rname + 12)?;
            let minimum = read_u32(packet, after_rname + 16)?;
            Ok(DnsRecordData::Soa {
                mname,
                rname,
                serial,
                refresh,
                retry,
                expire,
                minimum,
            })
        }
        33 => {
            if rdata.len() < 7 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS SRV record is truncated",
                });
            }
            let priority = read_u16(packet, start)?;
            let weight = read_u16(packet, start + 2)?;
            let port = read_u16(packet, start + 4)?;
            let (target, next) = decode_dns_name(packet, start + 6)?;
            if next != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS SRV record contains trailing bytes",
                });
            }
            Ok(DnsRecordData::Srv {
                priority,
                weight,
                port,
                target,
            })
        }
        35 => {
            if rdata.len() < 7 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS NAPTR record is truncated",
                });
            }
            let order = read_u16(packet, start)?;
            let preference = read_u16(packet, start + 2)?;
            let mut pos = start + 4;
            let flags = read_char_string(packet, &mut pos, end)?;
            let service = read_char_string(packet, &mut pos, end)?;
            let regexp = read_char_string(packet, &mut pos, end)?;
            if pos >= end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS NAPTR replacement field is missing",
                });
            }
            let (replacement, next) = decode_dns_name(packet, pos)?;
            if next != end {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS NAPTR record contains trailing bytes",
                });
            }
            Ok(DnsRecordData::Naptr {
                order,
                preference,
                flags,
                service,
                regexp,
                replacement,
            })
        }
        52 => {
            if rdata.len() < 3 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS TLSA record is truncated",
                });
            }
            Ok(DnsRecordData::Tlsa {
                cert_usage: rdata[0],
                selector: rdata[1],
                matching_type: rdata[2],
                data: rdata[3..].to_vec(),
            })
        }
        257 => {
            if rdata.len() < 2 {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS CAA record is truncated",
                });
            }
            let critical = rdata[0];
            let tag_len = usize::from(rdata[1]);
            // RFC 8659 §4.1.1: tag length is 1..=15 and every tag byte is
            // an ASCII alphanumeric (rejects empty tags, control chars,
            // `__proto__`, `constructor`, and non-ASCII bytes).
            if !(1..=15).contains(&tag_len) {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS CAA tag length is out of range",
                });
            }
            if 2 + tag_len > rdata.len() {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS CAA tag exceeds RDATA bounds",
                });
            }
            if !rdata[2..2 + tag_len]
                .iter()
                .all(|b| b.is_ascii_alphanumeric())
            {
                return Err(NodeCoreError::InvalidInput {
                    reason: "DNS CAA tag contains invalid bytes",
                });
            }
            let tag = String::from_utf8_lossy(&rdata[2..2 + tag_len]).into_owned();
            let value = String::from_utf8_lossy(&rdata[2 + tag_len..]).into_owned();
            Ok(DnsRecordData::Caa {
                critical,
                tag,
                value,
            })
        }
        _ => Ok(DnsRecordData::Other {
            rtype,
            rdata: rdata.to_vec(),
        }),
    }
}

fn read_char_string(packet: &[u8], pos: &mut usize, end: usize) -> Result<String, NodeCoreError> {
    if *pos >= end {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS character-string length byte missing",
        });
    }
    let len = usize::from(packet[*pos]);
    if len > DNS_MAX_CHAR_STRING_LEN || *pos + 1 + len > end {
        return Err(NodeCoreError::InvalidInput {
            reason: "DNS character-string exceeds RDATA bounds",
        });
    }
    let slice = &packet[*pos + 1..*pos + 1 + len];
    *pos += 1 + len;
    Ok(String::from_utf8_lossy(slice).into_owned())
}

fn decode_dns_name(packet: &[u8], start_offset: usize) -> Result<(String, usize), NodeCoreError> {
    let mut labels: Vec<String> = Vec::new();
    let mut total_len = 0usize;
    let mut offset = start_offset;
    let mut return_offset: Option<usize> = None;
    let mut jumps = 0usize;

    loop {
        if offset >= packet.len() {
            return Err(NodeCoreError::InvalidInput {
                reason: "DNS domain name extends past packet end",
            });
        }
        let len_byte = packet[offset];
        match len_byte & 0xC0 {
            0x00 => {
                let label_len = usize::from(len_byte);
                if label_len == 0 {
                    let final_next = return_offset.unwrap_or(offset + 1);
                    if labels.is_empty() {
                        return Ok((".".to_owned(), final_next));
                    }
                    return Ok((labels.join("."), final_next));
                }
                if label_len > DNS_MAX_LABEL_LEN {
                    return Err(NodeCoreError::InputTooLarge {
                        limit: DNS_MAX_LABEL_LEN,
                        actual: Some(label_len),
                    });
                }
                let label_start = offset + 1;
                let label_end = label_start + label_len;
                if label_end > packet.len() {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "DNS label extends past packet end",
                    });
                }
                let added = label_len + usize::from(!labels.is_empty());
                total_len += added;
                if total_len > DNS_MAX_NAME_LEN {
                    return Err(NodeCoreError::InputTooLarge {
                        limit: DNS_MAX_NAME_LEN,
                        actual: Some(total_len),
                    });
                }
                let label_bytes = &packet[label_start..label_end];
                if !label_bytes
                    .iter()
                    // Presentation names use dots as separators. A literal
                    // dot inside a wire label cannot be represented losslessly.
                    .all(|&b| b.is_ascii() && b >= 0x21 && b != 0x7f && b != b'.')
                {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "DNS response label contains invalid bytes",
                    });
                }
                labels.push(String::from_utf8_lossy(label_bytes).into_owned());
                offset = label_end;
            }
            0xC0 => {
                if offset + 1 >= packet.len() {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "truncated DNS compression pointer",
                    });
                }
                jumps += 1;
                if jumps > DNS_MAX_POINTER_JUMPS {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "DNS compression pointer jump limit exceeded",
                    });
                }
                let ptr = ((usize::from(len_byte & 0x3F)) << 8) | usize::from(packet[offset + 1]);
                // Enforce strict backward progress past the 12-byte header to eliminate cycles.
                if ptr < 12 || ptr >= offset {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "invalid or cyclic DNS compression pointer target",
                    });
                }
                if return_offset.is_none() {
                    return_offset = Some(offset + 2);
                }
                offset = ptr;
            }
            _ => {
                return Err(NodeCoreError::InvalidInput {
                    reason: "invalid DNS label type bits",
                });
            }
        }
    }
}

fn read_u16(packet: &[u8], offset: usize) -> Result<u16, NodeCoreError> {
    let bytes: [u8; 2] = packet
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or(NodeCoreError::InvalidInput {
            reason: "truncated 16-bit integer in DNS packet",
        })?;
    Ok(u16::from_be_bytes(bytes))
}

fn read_u32(packet: &[u8], offset: usize) -> Result<u32, NodeCoreError> {
    let bytes: [u8; 4] = packet
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or(NodeCoreError::InvalidInput {
            reason: "truncated 32-bit integer in DNS packet",
        })?;
    Ok(u32::from_be_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn caa_malicious_tags_cannot_overwrite_fixed_fields() {
        for tag in [
            "critical",
            "Critical",
            "CRITICAL",
            "type",
            "TYPE",
            "__proto__",
            "",
            "a b",
            "é",
        ] {
            let value = dns_data_to_json(
                DnsRecordData::Caa {
                    critical: 128,
                    tag: tag.to_owned(),
                    value: "evil.example".to_owned(),
                },
                60,
                false,
            )
            .unwrap();
            let obj = value.as_object().unwrap();
            assert_eq!(
                obj.get("critical").unwrap(),
                &serde_json::json!(128),
                "tag {tag:?}"
            );
            assert_eq!(
                obj.get("type").unwrap(),
                &serde_json::json!("CAA"),
                "tag {tag:?}"
            );
            if tag != "issue" {
                assert!(
                    obj.get(tag).is_none() || tag == "critical" || tag == "type",
                    "tag {tag:?} must not become a dynamic key: {obj:?}"
                );
            }
        }
        // A legitimate tag still becomes the dynamic key.
        let value = dns_data_to_json(
            DnsRecordData::Caa {
                critical: 0,
                tag: "issue".to_owned(),
                value: "ca.example".to_owned(),
            },
            60,
            false,
        )
        .unwrap();
        assert_eq!(value["issue"], serde_json::json!("ca.example"));
        // TLSA data travels as compact hex, not a number array.
        let tlsa = dns_data_to_json(
            DnsRecordData::Tlsa {
                cert_usage: 3,
                selector: 1,
                matching_type: 1,
                data: vec![0xab, 0xcd, 0x12, 0x34],
            },
            60,
            false,
        )
        .unwrap();
        assert_eq!(tlsa["data"], serde_json::json!("abcd1234"));
    }

    #[test]
    fn caa_parse_rejects_invalid_tags() {
        // Build a minimal response packet carrying one CAA answer and
        // verify parse_rdata validation via parse_dns_response_checked.
        fn packet_with_caa(tag: &[u8]) -> Vec<u8> {
            let mut pkt = Vec::new();
            pkt.extend_from_slice(&1u16.to_be_bytes()); // id
            pkt.extend_from_slice(&0x8180u16.to_be_bytes()); // flags
            pkt.extend_from_slice(&1u16.to_be_bytes()); // qd
            pkt.extend_from_slice(&1u16.to_be_bytes()); // an
            pkt.extend_from_slice(&0u16.to_be_bytes()); // ns
            pkt.extend_from_slice(&0u16.to_be_bytes()); // ar
            // question: www.example A IN
            for label in ["www", "example"] {
                pkt.push(label.len() as u8);
                pkt.extend_from_slice(label.as_bytes());
            }
            pkt.push(0);
            pkt.extend_from_slice(&257u16.to_be_bytes());
            pkt.extend_from_slice(&1u16.to_be_bytes());
            // answer: pointer, type 257, class 1, ttl 60, rdlen, rdata
            pkt.extend_from_slice(&[0xc0, 0x0c]);
            pkt.extend_from_slice(&257u16.to_be_bytes());
            pkt.extend_from_slice(&1u16.to_be_bytes());
            pkt.extend_from_slice(&60u32.to_be_bytes());
            let rdlen = (2 + tag.len() + 1) as u16;
            pkt.extend_from_slice(&rdlen.to_be_bytes());
            pkt.push(128);
            pkt.push(tag.len() as u8);
            pkt.extend_from_slice(tag);
            pkt.push(b'x');
            pkt
        }
        for (tag, valid) in [
            (b"issue".as_slice(), true),
            (b"critical".as_slice(), true), // parses; JSON layer refuses the key
            (b"__proto__".as_slice(), false),
            (b"".as_slice(), false),
            (b"has space".as_slice(), false),
            ("é".as_bytes(), false),
            (b"0123456789abcdef".as_slice(), false), // 16 bytes > 15
        ] {
            let pkt = packet_with_caa(tag);
            let result = parse_dns_response_checked(&pkt, 1, "www.example", 257);
            assert_eq!(result.is_ok(), valid, "tag {tag:?}");
        }
    }

    #[test]
    fn certificate_time_rejects_non_ascii_offsets_without_panicking() {
        // Regression (H1): a peer-controlled GeneralizedTime whose zone
        // offset starts with a multi-byte char used to panic on the
        // `offset[0..2]` slice (UTF-8 boundary inside `é`).
        assert_eq!(
            format_certificate_time(0x18, "20260101000000+aéa".as_bytes()),
            None
        );
        assert_eq!(
            format_certificate_time(0x18, "20260101000000+éééé".as_bytes()),
            None
        );
        assert_eq!(
            format_certificate_time(0x17, "260101000000+aéa".as_bytes()),
            None
        );
        assert_eq!(
            format_certificate_time(0x18, "20260101000000+05é0".as_bytes()),
            None
        );
        // Non-ASCII in the digit run is rejected, not sliced.
        assert_eq!(
            format_certificate_time(0x18, "2026é101000000Z".as_bytes()),
            None
        );
        // Well-formed offsets still convert to UTC.
        assert_eq!(
            format_certificate_time(0x18, b"20260101000000Z").as_deref(),
            Some("Jan  1 00:00:00 2026 GMT")
        );
        assert_eq!(
            format_certificate_time(0x18, b"20260101010000+0100").as_deref(),
            Some("Jan  1 00:00:00 2026 GMT")
        );
        assert_eq!(
            format_certificate_time(0x17, b"260101000000Z").as_deref(),
            Some("Jan  1 00:00:00 2026 GMT")
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_inode_is_symlink_safe() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "vael-unix-inode-{}-{}.sock",
            std::process::id(),
            9183
        ));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let path_str = path.to_str().unwrap();
        let inode = unix_socket_inode(path_str);
        assert!(
            inode.is_some(),
            "socket inode captured via symlink_metadata"
        );
        // A symlink at a different path must never resolve to the socket,
        // and unlink must not follow it.
        let link = dir.join(format!(
            "vael-unix-link-{}-{}.sock",
            std::process::id(),
            9183
        ));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(unix_socket_inode(link.to_str().unwrap()), None);
        assert!(!unlink_unix_socket_if_same(link.to_str().unwrap(), inode));
        assert!(path.exists());
        // chmod only applies to the real socket file, never via the symlink.
        assert!(!chmod_unix_socket_if_same(
            link.to_str().unwrap(),
            0o666,
            inode
        ));
        assert!(chmod_unix_socket_if_same(path_str, 0o666, inode));
        // Inode-checked unlink removes the real socket file exactly once.
        assert!(unlink_unix_socket_if_same(path_str, inode));
        assert!(!path.exists());
        assert!(!unlink_unix_socket_if_same(path_str, inode));
        let _ = std::fs::remove_file(&link);
        drop(listener);
    }

    #[test]
    fn ip_classification_is_strict() {
        assert_eq!(is_ip("0.0.0.0"), 4);
        assert_eq!(is_ip("192.168.1.1"), 4);
        assert_eq!(is_ip("::1"), 6);
        assert_eq!(is_ip("2001:db8::1"), 6);
        assert_eq!(is_ip("::ffff:127.0.0.1"), 6);

        // Reject whitespace, ports, brackets, leading zeros, zone IDs
        for bad in [
            "",
            " 127.0.0.1",
            "127.0.0.1 ",
            "127.0.0.1:8080",
            "01.02.03.04",
            "256.0.0.1",
            "[::1]",
            "[::1]:443",
            "fe80::1%eth0",
            "example.com",
        ] {
            assert_eq!(is_ip(bad), 0, "expected 0 for {bad:?}");
            assert!(!is_ipv4(bad));
            assert!(!is_ipv6(bad));
        }
    }

    #[test]
    fn blocklist_subnet_and_range_containment() {
        let v4: Ipv4Addr = "10.20.30.40".parse().unwrap();
        let net4: Ipv4Addr = "10.20.0.0".parse().unwrap();
        assert!(ipv4_in_subnet(v4, net4, 16).unwrap());
        assert!(!ipv4_in_subnet(v4, net4, 24).unwrap());
        assert!(ipv4_in_subnet(v4, net4, 0).unwrap());
        assert_eq!(
            ipv4_in_subnet(v4, net4, 33).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        let v6: Ipv6Addr = "2001:db8:abcd::1".parse().unwrap();
        let net6: Ipv6Addr = "2001:db8::".parse().unwrap();
        assert!(ipv6_in_subnet(v6, net6, 32).unwrap());
        assert!(!ipv6_in_subnet(v6, net6, 64).unwrap());
        assert_eq!(
            ipv6_in_subnet(v6, net6, 129).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        // Family-strict (Node BlockList): IPv4-mapped IPv6 never matches IPv4 rules.
        let mapped: IpAddr = "::ffff:10.20.30.40".parse().unwrap();
        assert!(!ip_in_subnet(mapped, IpAddr::V4(net4), 16).unwrap());
        assert!(
            !ip_in_range(
                mapped,
                IpAddr::V4("10.20.0.1".parse().unwrap()),
                IpAddr::V4("10.20.255.254".parse().unwrap()),
            )
            .unwrap()
        );
        assert!(
            !ip_in_subnet(
                IpAddr::V4(v4),
                IpAddr::V6("::ffff:10.20.0.0".parse().unwrap()),
                120,
            )
            .unwrap()
        );

        // Inverted range rejected
        assert_eq!(
            ip_in_range(
                IpAddr::V4(v4),
                IpAddr::V4("10.20.0.10".parse().unwrap()),
                IpAddr::V4("10.20.0.1".parse().unwrap()),
            )
            .unwrap_err()
            .code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn dns_query_builds_and_validates_bounds() {
        let pkt = build_dns_query(0x1234, "example.com", DnsRecordType::A.as_u16()).unwrap();
        assert_eq!(&pkt[0..2], &[0x12, 0x34]);
        assert_eq!(&pkt[2..4], &[0x01, 0x00]); // RD=1
        assert_eq!(&pkt[4..6], &[0x00, 0x01]); // QDCOUNT=1
        // Labels: 7 example 3 com 0
        assert_eq!(pkt[12], 7);
        assert_eq!(&pkt[13..20], b"example");
        assert_eq!(pkt[20], 3);
        assert_eq!(&pkt[21..24], b"com");
        assert_eq!(pkt[24], 0);
        assert_eq!(&pkt[25..29], &[0x00, 0x01, 0x00, 0x01]);

        let root_pkt = build_dns_query(1, ".", DnsRecordType::Ns.as_u16()).unwrap();
        assert_eq!(root_pkt[12], 0);

        assert_eq!(
            build_dns_query(1, "", 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            build_dns_query(1, "a..b", 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            build_dns_query(1, &format!("{}.com", "a".repeat(64)), 1)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );
        let long_name = vec!["a".repeat(50); 5].join("."); // 5*50 + 4 = 254 > 253
        assert_eq!(
            build_dns_query(1, &long_name, 1).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
        assert_eq!(
            build_dns_query(1, "example.com", 9999).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    fn build_test_response(
        id: u16,
        flags: u16,
        question: &[u8],
        answers: &[u8],
        ancount: u16,
    ) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&id.to_be_bytes());
        p.extend_from_slice(&flags.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes()); // qdcount
        p.extend_from_slice(&ancount.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(question);
        p.extend_from_slice(answers);
        p
    }

    #[test]
    fn dns_response_decodes_all_supported_record_types() {
        // Question: example.com, A (1), IN (1)
        let mut q = encode_dns_name("example.com").unwrap();
        let q_len = q.len();
        q.extend_from_slice(&1u16.to_be_bytes());
        q.extend_from_slice(&1u16.to_be_bytes());

        // Compressed pointer to offset 12 (example.com)
        let ptr_name = [0xC0u8, 12u8];
        let mut ans = Vec::new();

        // 1. A: 93.184.216.34
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&300u32.to_be_bytes());
        ans.extend_from_slice(&4u16.to_be_bytes());
        ans.extend_from_slice(&[93, 184, 216, 34]);

        // 2. AAAA: 2001:db8::1
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&28u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&300u32.to_be_bytes());
        ans.extend_from_slice(&16u16.to_be_bytes());
        let v6: Ipv6Addr = "2001:db8::1".parse().unwrap();
        ans.extend_from_slice(&v6.octets());

        // 3. MX: 10 mail.example.com (using compression pointer to offset 12)
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&15u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&600u32.to_be_bytes());
        let mut mx_rdata = vec![0x00, 10]; // pref 10
        mx_rdata.push(4);
        mx_rdata.extend_from_slice(b"mail");
        mx_rdata.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&(mx_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&mx_rdata);

        // 4. TXT: "v=spf1" " -all"
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&16u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&120u32.to_be_bytes());
        let mut txt_rdata = Vec::new();
        txt_rdata.push(6);
        txt_rdata.extend_from_slice(b"v=spf1");
        txt_rdata.push(5);
        txt_rdata.extend_from_slice(b" -all");
        ans.extend_from_slice(&(txt_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&txt_rdata);

        // 5. SRV: 0 5 5060 sip.example.com
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&33u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&60u32.to_be_bytes());
        let mut srv_rdata = Vec::new();
        srv_rdata.extend_from_slice(&0u16.to_be_bytes());
        srv_rdata.extend_from_slice(&5u16.to_be_bytes());
        srv_rdata.extend_from_slice(&5060u16.to_be_bytes());
        srv_rdata.extend_from_slice(&encode_dns_name("sip.example.com").unwrap());
        ans.extend_from_slice(&(srv_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&srv_rdata);

        // 6. SOA
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&6u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&60u32.to_be_bytes());
        let mut soa_rdata = Vec::new();
        soa_rdata.extend_from_slice(&encode_dns_name("ns1.example.com").unwrap());
        soa_rdata.extend_from_slice(&encode_dns_name("hostmaster.example.com").unwrap());
        soa_rdata.extend_from_slice(&1u32.to_be_bytes());
        soa_rdata.extend_from_slice(&7200u32.to_be_bytes());
        soa_rdata.extend_from_slice(&900u32.to_be_bytes());
        soa_rdata.extend_from_slice(&1209600u32.to_be_bytes());
        soa_rdata.extend_from_slice(&86400u32.to_be_bytes());
        ans.extend_from_slice(&(soa_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&soa_rdata);

        // 7. NAPTR
        ans.extend_from_slice(&ptr_name);
        ans.extend_from_slice(&35u16.to_be_bytes());
        ans.extend_from_slice(&1u16.to_be_bytes());
        ans.extend_from_slice(&60u32.to_be_bytes());
        let mut naptr_rdata = Vec::new();
        naptr_rdata.extend_from_slice(&100u16.to_be_bytes());
        naptr_rdata.extend_from_slice(&10u16.to_be_bytes());
        naptr_rdata.push(1);
        naptr_rdata.extend_from_slice(b"s");
        naptr_rdata.push(7);
        naptr_rdata.extend_from_slice(b"SIP+D2U");
        naptr_rdata.push(0);
        naptr_rdata.extend_from_slice(&encode_dns_name("_sip._udp.example.com").unwrap());
        ans.extend_from_slice(&(naptr_rdata.len() as u16).to_be_bytes());
        ans.extend_from_slice(&naptr_rdata);

        // 8. NS / CNAME / PTR
        for (rtype, target) in [
            (2u16, "ns1.example.com"),
            (5, "alias.example.com"),
            (12, "host.example.com"),
        ] {
            ans.extend_from_slice(&ptr_name);
            ans.extend_from_slice(&rtype.to_be_bytes());
            ans.extend_from_slice(&1u16.to_be_bytes());
            ans.extend_from_slice(&300u32.to_be_bytes());
            let name_bytes = encode_dns_name(target).unwrap();
            ans.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
            ans.extend_from_slice(&name_bytes);
        }

        let _ = q_len;
        let pkt = build_test_response(0x4242, 0x8180, &q, &ans, 10);
        let parsed = parse_dns_response(&pkt, 0x4242, 255).unwrap();
        assert_eq!(parsed.id, 0x4242);
        assert_eq!(parsed.rcode, 0);
        assert!(parsed.recursion_available);
        assert_eq!(parsed.answers.len(), 10);
        assert_eq!(
            parsed.answers[0].data,
            DnsRecordData::A(Ipv4Addr::new(93, 184, 216, 34))
        );
        assert_eq!(parsed.answers[1].data, DnsRecordData::Aaaa(v6));
        assert_eq!(
            parsed.answers[2].data,
            DnsRecordData::Mx {
                preference: 10,
                exchange: "mail.example.com".to_owned()
            }
        );
        assert_eq!(
            parsed.answers[3].data,
            DnsRecordData::Txt(vec![b"v=spf1".to_vec(), b" -all".to_vec()])
        );
        assert_eq!(
            parsed.answers[4].data,
            DnsRecordData::Srv {
                priority: 0,
                weight: 5,
                port: 5060,
                target: "sip.example.com".to_owned()
            }
        );
        assert!(matches!(
            parsed.answers[5].data,
            DnsRecordData::Soa { serial: 1, .. }
        ));
        assert!(matches!(
            parsed.answers[6].data,
            DnsRecordData::Naptr {
                order: 100,
                preference: 10,
                ..
            }
        ));
        assert_eq!(
            parsed.answers[7].data,
            DnsRecordData::Ns("ns1.example.com".to_owned())
        );
        assert_eq!(
            parsed.answers[8].data,
            DnsRecordData::Cname("alias.example.com".to_owned())
        );
        assert_eq!(
            parsed.answers[9].data,
            DnsRecordData::Ptr("host.example.com".to_owned())
        );
    }

    #[test]
    fn dns_rejects_a_literal_dot_inside_a_question_label() {
        let mut packet = build_dns_query(7, "a.b", DnsRecordType::A.as_u16()).unwrap();
        packet[2] = 0x81; // response, recursion desired
        assert!(parse_dns_response_checked(&packet, 7, "A.B.", 1).is_ok());
        packet.splice(12..17, [3, b'a', b'.', b'b', 0]);
        assert_eq!(
            parse_dns_response_checked(&packet, 7, "a.b", 1)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn dns_parser_rejects_compression_bombs_and_malformed_packets() {
        // 1. Self-referential pointer loop at offset 12 -> 12
        let self_loop = [
            0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 12, 0x00,
            0x01, 0x00, 0x01,
        ];
        assert_eq!(
            parse_dns_response(&self_loop, 1, 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        // 2. Mutual 2-cycle pointer loop (12 -> 14, 14 -> 12)
        let two_cycle = [
            0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 14, 0xC0,
            12, 0x00, 0x01, 0x00, 0x01,
        ];
        assert_eq!(
            parse_dns_response(&two_cycle, 1, 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        // 3. Pointer into header (offset < 12)
        let header_ptr = [
            0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00,
            0x00, 0x01, 0x00, 0x01,
        ];
        assert_eq!(
            parse_dns_response(&header_ptr, 1, 1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        // 4. Chain of 18 backward pointers (> DNS_MAX_POINTER_JUMPS = 16)
        let mut chain = vec![
            0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        // offset 12: "a" + root
        chain.extend_from_slice(&[1, b'a', 0]); // len 3, ends at 15
        // offset 15..51: 18 pointers, each pointing 2 bytes back (start at 12)
        let mut prev = 12u16;
        for _ in 0..18 {
            let cur = chain.len() as u16;
            chain.push(0xC0 | ((prev >> 8) as u8));
            chain.push((prev & 0xFF) as u8);
            prev = cur;
        }
        // Question points to last pointer at `prev` (or decode directly at `prev`)
        assert_eq!(
            decode_dns_name(&chain, usize::from(prev))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidInput
        );

        // 5. Oversized RR count (> 512)
        let too_many_rrs = [
            0x00, 0x01, 0x81, 0x80, 0x00, 0x00, 0x02, 0x01, 0x00, 0x00, 0x00,
            0x00, // ancount=513
        ];
        assert_eq!(
            parse_dns_response(&too_many_rrs, 1, 1).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );

        // 6. Truncated inputs must never panic
        for len in 0..=12 {
            assert!(parse_dns_response(&self_loop[..len], 1, 1).is_err());
        }
    }

    #[test]
    fn socket_caps_are_bounded_and_sized_from_fd_limit() {
        let sockets = max_open_sockets();
        assert!((512..=1024).contains(&sockets));
        let servers = max_open_servers();
        assert!((64..=128).contains(&servers));
        assert!(servers <= sockets);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn tcp_keepalive_and_linger_use_real_socket_options() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        for stream in [&peer, &accepted] {
            tcp_set_keepalive(stream, true, 60_000).unwrap();
            assert!(tcp_keepalive_enabled(stream).unwrap());
            tcp_set_keepalive(stream, false, 0).unwrap();
            assert!(!tcp_keepalive_enabled(stream).unwrap());
            tcp_reset_linger(stream).unwrap();
        }
        let listener =
            bind_tcp_listener(SocketAddr::from(([127, 0, 0, 1], 0)), 7, Some(true)).unwrap();
        assert!(listener.local_addr().unwrap().port() > 0);
        // IPv6-only bind succeeds where loopback v6 exists and refuses v4.
        if let Ok(v6) = bind_tcp_listener(
            SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], 0)),
            7,
            Some(true),
        ) {
            assert!(v6.local_addr().unwrap().is_ipv6());
        }
    }

    fn decode_hex_16(hex: &str) -> [u8; 16] {
        let bytes = hex.as_bytes();
        assert_eq!(bytes.len(), 32, "expected 16 bytes as hex");
        let mut out = [0u8; 16];
        for i in 0..16 {
            let hi = (bytes[2 * i] as char).to_digit(16).expect("hex digit") as u8;
            let lo = (bytes[2 * i + 1] as char).to_digit(16).expect("hex digit") as u8;
            out[i] = (hi << 4) | lo;
        }
        out
    }

    #[test]
    fn aes128_cbc_and_hmac_match_published_vectors() {
        // NIST SP 800-38A F.2.1 first block.
        let key = decode_hex_16("2b7e151628aed2a6abf7158809cf4f3c");
        let iv = decode_hex_16("000102030405060708090a0b0c0d0e0f");
        let plain = [
            0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96, 0xe9, 0x3d, 0x7e, 0x11, 0x73, 0x93,
            0x17, 0x2a,
        ];
        let encrypted = aes128_cbc_encrypt(&key, &iv, &plain);
        assert_eq!(encrypted.len(), 32);
        assert_eq!(
            &encrypted[..16],
            &[
                0x76, 0x49, 0xab, 0xac, 0x81, 0x19, 0xb2, 0x46, 0xce, 0xe9, 0x8e, 0x9b, 0x12, 0xe9,
                0x19, 0x7d,
            ]
        );
        assert_eq!(aes128_cbc_decrypt(&key, &iv, &encrypted).unwrap(), plain);
        assert!(aes128_cbc_decrypt(&key, &iv, &encrypted[..15]).is_none());
        // RFC 4231 test case 1.
        let mac = hmac_sha256(&[0x0bu8; 20], b"Hi There");
        assert_eq!(
            mac.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        // RFC 5077 ticket round-trip and tamper rejection.
        let ticket_key = [7u8; 48];
        let ticket = rfc5077_encrypt_ticket(&ticket_key, b"session-state").unwrap();
        assert_eq!(
            rfc5077_decrypt_ticket(&ticket_key, &ticket).unwrap(),
            b"session-state"
        );
        let mut forged = ticket.clone();
        forged[20] ^= 1;
        assert!(rfc5077_decrypt_ticket(&ticket_key, &forged).is_none());
        let mut wrong_name = ticket;
        wrong_name[0] ^= 1;
        assert!(rfc5077_decrypt_ticket(&ticket_key, &wrong_name).is_none());
    }

    #[test]
    fn peer_certificate_metadata_includes_node_fields() {
        let mut params = rcgen::CertificateParams::new(vec![
            "localhost".to_owned(),
            "127.0.0.1".to_owned(),
            "::1".to_owned(),
        ])
        .unwrap();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "localhost");
        let key_pair = rcgen::KeyPair::generate().unwrap();
        let certified = params.self_signed(&key_pair).unwrap();
        let der = certified.der().to_vec();
        let meta = extract_peer_cert_metadata(&der);
        assert_eq!(meta["subject"]["CN"], "localhost");
        assert_eq!(meta["issuer"]["CN"], "localhost");
        let san = meta["subjectaltname"].as_str().unwrap();
        assert!(san.contains("DNS:localhost"), "{san}");
        assert!(san.contains("IP Address:127.0.0.1"), "{san}");
        assert!(san.contains("IP Address:::1"), "{san}");
        assert!(!meta["serialNumber"].as_str().unwrap().is_empty());
        assert!(meta["valid_from"].as_str().unwrap().ends_with("GMT"));
        assert!(meta["valid_to"].as_str().unwrap().ends_with("GMT"));
        assert_eq!(meta["fingerprint"].as_str().unwrap().split(':').count(), 20);
        assert_eq!(
            meta["fingerprint256"].as_str().unwrap().split(':').count(),
            32
        );
        assert_eq!(
            meta["fingerprint512"].as_str().unwrap().split(':').count(),
            64
        );
        assert_eq!(meta["raw"].as_array().unwrap().len(), der.len());
        let chain = extract_peer_cert_chain_metadata(&[der.clone(), der]);
        assert_eq!(chain.len(), 2);
    }
}
