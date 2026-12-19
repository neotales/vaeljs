//! Isolate-scoped Tokio UDP sockets. Removing a handle drops its cancellation
//! sender, waking both send and receive without spawning background tasks.
//! I/O futures only upgrade a weak socket reference for one readiness poll,
//! so close releases the port before JS gets its close notification.

use std::cell::RefCell;
use std::future::poll_fn;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::rc::Rc;
use std::task::Poll;

use deno_core::{OpState, ToV8, op2, v8};
use tokio::io::ReadBuf;
use tokio::net::UdpSocket;
use tokio::sync::watch;
use vaeljs_node_core::dgram::{self, Bound, DgramError, Entry, SocketTable, address_parts};

use crate::node_net_tls_dns::{NetOpError, node_err};

type Address = (String, &'static str, u16);
struct Packet(Vec<u8>, Address);
pub(crate) struct Socket {
    io: Rc<UdpSocket>,
    recv_cancel: watch::Sender<()>,
    send_cancel: watch::Sender<()>,
    /// Reused receive scratch (NDGRAM-03): allocated once at bind and
    /// lent to each pending receive, so a datagram costs no 64 KiB
    /// zeroing nor a second multi-KiB allocation.
    scratch: Rc<RefCell<Vec<u8>>>,
}
pub(crate) type NodeDgramState = SocketTable<Socket>;

impl<'s> ToV8<'s> for Packet {
    type Error = NetOpError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'s, 'i>,
    ) -> Result<v8::Local<'s, v8::Value>, Self::Error> {
        let (address, family, port) = self.1;
        let conversion_error = || node_err("EIO", "Failed to materialize UDP datagram");
        let address = v8::String::new(scope, &address).ok_or_else(conversion_error)?;
        let family = v8::String::new(scope, family).ok_or_else(conversion_error)?;
        let port = v8::Integer::new_from_unsigned(scope, port.into());
        let peer =
            v8::Array::new_with_elements(scope, &[address.into(), family.into(), port.into()]);
        let size = self.0.len();
        let buffer = if size == 0 {
            v8::ArrayBuffer::new(scope, 0)
        } else {
            let store = v8::ArrayBuffer::new_backing_store_from_bytes(self.0.into_boxed_slice());
            v8::ArrayBuffer::with_backing_store(scope, &store.make_shared())
        };
        let bytes = v8::Uint8Array::new(scope, buffer, 0, size).ok_or_else(conversion_error)?;
        let keys = [
            v8::String::new(scope, "0")
                .ok_or_else(conversion_error)?
                .into(),
            v8::String::new(scope, "1")
                .ok_or_else(conversion_error)?
                .into(),
        ];
        let null = v8::null(scope);
        // A Promise resolution must not consult guest Object.prototype.then.
        Ok(v8::Object::with_prototype_and_properties(
            scope,
            null.into(),
            &keys,
            &[bytes.into(), peer.into()],
        )
        .into())
    }
}

impl From<DgramError> for NetOpError {
    fn from(error: DgramError) -> Self {
        node_err(error.code, error.message)
    }
}

#[op2(fast)]
pub(crate) fn op_node_dgram_create(state: &mut OpState, ipv6: bool) -> Result<u32, NetOpError> {
    Ok(state.borrow_mut::<NodeDgramState>().create(ipv6)?)
}

#[op2(fast)]
pub(crate) fn op_node_dgram_close(state: &mut OpState, id: u32) {
    state.borrow_mut::<NodeDgramState>().remove(id);
}

#[op2(fast)]
pub(crate) fn op_node_dgram_ip_family(#[string] host: &str) -> u32 {
    dgram::numeric_address(host, 0).map_or(0, |addr| if addr.is_ipv6() { 6 } else { 4 })
}

#[op2]
#[string]
pub(crate) async fn op_node_dgram_lookup(
    state: Rc<RefCell<OpState>>,
    id: u32,
    #[string] host: String,
    ipv6: bool,
) -> Result<String, NetOpError> {
    let lookup = state
        .borrow()
        .borrow::<NodeDgramState>()
        .get(id)?
        .admit_lookup()?;
    drop(state);
    // NDGRAM-01: move the admitted lookup (owning its per-runtime and
    // process-wide permits) into the blocking job so permits stay held
    // until `getaddrinfo` actually returns, even past our deadline —
    // matching Lite and `resolve_host_bounded`. Aborting/dropping the
    // task handle only detaches it; the closure keeps the permits.
    let mut task = tokio::task::spawn_blocking(move || lookup.resolve(&host, ipv6));
    match tokio::time::timeout(std::time::Duration::from_secs(10), &mut task).await {
        Ok(result) => Ok(result.map_err(|_| DgramError::lookup())??),
        Err(_) => {
            task.abort();
            Err(node_err("ETIMEDOUT", "UDP hostname lookup timed out"))
        }
    }
}

#[op2]
pub(crate) fn op_node_dgram_bind(
    state: &mut OpState,
    id: u32,
    #[string] host: &str,
    port: u16,
    #[serde] (reuse, only_v6, recv, send, reuse_port): (bool, bool, u32, u32, bool),
) -> Result<(), NetOpError> {
    let entry = state.borrow_mut::<NodeDgramState>().get_mut(id)?;
    if entry.bound.is_some() {
        return Err(node_err(
            "ERR_SOCKET_ALREADY_BOUND",
            "UDP socket is already bound",
        ));
    }
    let addr = dgram::address(host, port, entry.ipv6)?;
    let (socket, local) = dgram::bind(addr, reuse, only_v6, recv, send, reuse_port)?;
    let socket = UdpSocket::from_std(socket).map_err(DgramError::from)?;
    entry.bound = Some(Bound {
        socket: Socket {
            io: Rc::new(socket),
            recv_cancel: watch::channel(()).0,
            send_cancel: watch::channel(()).0,
            scratch: Rc::new(RefCell::new(vec![0; dgram::RECV_CAPACITY])),
        },
        local,
    });
    Ok(())
}

#[op2]
#[serde]
pub(crate) fn op_node_dgram_connect(
    state: &mut OpState,
    id: u32,
    #[string] host: &str,
    port: u16,
) -> Result<Address, NetOpError> {
    let entry = state.borrow::<NodeDgramState>().get(id)?;
    let bound = entry.bound()?;
    let addr = dgram::address(host, port, entry.ipv6)?;
    bound.socket.send_cancel.send_replace(());
    dgram::socket_ref(&*bound.socket.io)
        .connect(&addr.into())
        .map_err(DgramError::from)?;
    let peer = bound.socket.io.peer_addr().map_err(DgramError::from)?;
    Ok(address_parts(peer))
}

#[op2]
#[serde]
pub(crate) fn op_node_dgram_address(state: &mut OpState, id: u32) -> Result<Address, NetOpError> {
    let bound = state.borrow::<NodeDgramState>().get(id)?.bound()?;
    Ok(address_parts(
        bound.socket.io.local_addr().map_err(DgramError::from)?,
    ))
}

#[op2(fast)]
pub(crate) fn op_node_dgram_disconnect(state: &mut OpState, id: u32) -> Result<(), NetOpError> {
    let bound = state.borrow::<NodeDgramState>().get(id)?.bound()?;
    bound.socket.send_cancel.send_replace(());
    Ok(dgram::disconnect(
        &dgram::socket_ref(&*bound.socket.io),
        bound.local,
    )?)
}

#[op2(fast)]
pub(crate) fn op_node_dgram_option(
    state: &mut OpState,
    id: u32,
    #[string] option: &str,
    value: u32,
) -> Result<u32, NetOpError> {
    let entry = state.borrow::<NodeDgramState>().get(id)?;
    let socket = &*entry.bound()?.socket.io;
    Ok(dgram::socket_option(
        &dgram::socket_ref(socket),
        entry.ipv6,
        option,
        value,
    )?)
}

#[op2(fast)]
pub(crate) fn op_node_dgram_membership(
    state: &mut OpState,
    id: u32,
    #[string] group: &str,
    #[string] interface: &str,
    join: bool,
) -> Result<(), NetOpError> {
    let entry = state.borrow::<NodeDgramState>().get(id)?;
    let socket = &*entry.bound()?.socket.io;
    Ok(dgram::membership(
        &dgram::socket_ref(socket),
        entry.ipv6,
        group,
        interface,
        join,
    )?)
}

#[op2(fast)]
pub(crate) fn op_node_dgram_source_specific_membership(
    state: &mut OpState,
    id: u32,
    #[string] group: &str,
    #[string] interface: &str,
    #[string] source: &str,
    join: bool,
) -> Result<(), NetOpError> {
    let entry = state.borrow::<NodeDgramState>().get(id)?;
    let socket = &*entry.bound()?.socket.io;
    Ok(dgram::source_specific_membership(
        &dgram::socket_ref(socket),
        entry.ipv6,
        group,
        interface,
        source,
        join,
    )?)
}

#[op2]
pub(crate) async fn op_node_dgram_recv(
    state: Rc<RefCell<OpState>>,
    id: u32,
) -> Result<Packet, NetOpError> {
    let (socket, mut cancel, _permit, scratch, ipv6) = {
        let state = state.borrow();
        let entry = state.borrow::<NodeDgramState>().get(id)?;
        let bound = entry.bound()?;
        let socket = &bound.socket;
        (
            Rc::downgrade(&socket.io),
            socket.recv_cancel.subscribe(),
            entry.admit_recv()?,
            socket.scratch.clone(),
            entry.ipv6,
        )
    };
    // NDGRAM-03: borrow the per-socket scratch for the duration of this
    // receive (the single receive permit guarantees exclusivity) instead
    // of zeroing a fresh 64 KiB buffer per datagram.
    let mut data = std::mem::take(&mut *scratch.borrow_mut());
    if data.len() < dgram::RECV_CAPACITY {
        data.resize(dgram::RECV_CAPACITY, 0);
    }
    let outcome = tokio::select! {
        biased;
        _ = cancel.changed() => Err(DgramError::closed()),
        result = poll_fn(|cx| {
            let Some(socket) = socket.upgrade() else { return Poll::Ready(Err(DgramError::closed())); };
            let mut buf = ReadBuf::new(&mut data);
            socket.poll_recv_from(cx, &mut buf)
                .map(|result| result.map(|peer| (buf.filled().len(), peer)).map_err(DgramError::from))
        }) => result,
    };
    let (size, peer) = match outcome {
        Ok(value) => value,
        Err(error) => {
            *scratch.borrow_mut() = data;
            return Err(error.into());
        }
    };
    let packet = data[..size].to_vec();
    *scratch.borrow_mut() = data;
    dgram::check_payload(size, ipv6)?;
    Ok(Packet(packet, address_parts(peer)))
}

fn send_target(
    entry: &Entry<Socket>,
    host: &str,
    port: u16,
) -> Result<Option<SocketAddr>, DgramError> {
    if host.is_empty() {
        Ok(None)
    } else {
        dgram::address(host, port, entry.ipv6).map(Some)
    }
}

#[op2(fast)]
pub(crate) fn op_node_dgram_try_send(
    state: &mut OpState,
    id: u32,
    #[buffer] data: &[u8],
    #[string] host: &str,
    port: u16,
) -> Result<i32, NetOpError> {
    let entry = state.borrow::<NodeDgramState>().get(id)?;
    dgram::check_payload(data.len(), entry.ipv6)?;
    let socket = &entry.bound()?.socket;
    let _permit = entry.admit_send()?;
    let io = dgram::socket_ref(&*socket.io);
    // The syscall can succeed before Tokio delivers a writable notification.
    match match send_target(entry, host, port)? {
        Some(addr) => io.send_to(data, &addr.into()),
        None => io.send(data),
    } {
        Ok(size) => Ok(size as i32),
        Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => Ok(-1),
        Err(err) => Err(DgramError::from(err).into()),
    }
}

#[op2]
pub(crate) async fn op_node_dgram_send(
    state: Rc<RefCell<OpState>>,
    id: u32,
    #[buffer(copy)] data: Vec<u8>,
    #[string] host: String,
    port: u16,
) -> Result<u32, NetOpError> {
    let (socket, mut cancel, target, _permit) = {
        let state = state.borrow();
        let entry = state.borrow::<NodeDgramState>().get(id)?;
        dgram::check_payload(data.len(), entry.ipv6)?;
        let socket = &entry.bound()?.socket;
        let permit = entry.admit_send()?;
        (
            Rc::downgrade(&socket.io),
            socket.send_cancel.subscribe(),
            send_target(entry, &host, port)?,
            permit,
        )
    };
    let size = tokio::select! {
        biased;
        change = cancel.changed() => return Err(if change.is_ok() {
            DgramError::new("ERR_SOCKET_DGRAM_NOT_CONNECTED", "UDP peer changed before the send")
        } else {
            DgramError::closed()
        }.into()),
        result = poll_fn(|cx| {
            let Some(socket) = socket.upgrade() else { return Poll::Ready(Err(DgramError::closed())); };
            match target {
                Some(addr) => socket.poll_send_to(cx, &data, addr),
                None => socket.poll_send(cx, &data),
            }.map(|result| result.map_err(DgramError::from))
        }) => result?,
    };
    Ok(size as u32)
}
