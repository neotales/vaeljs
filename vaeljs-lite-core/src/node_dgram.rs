//! Nonblocking std UDP I/O on one lazy driver per HostReactor. A read is
//! armed only while JS is awaiting its result, so the kernel buffers bursts
//! rather than an unbounded host-to-JS queue.

use std::cell::RefCell;
use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rquickjs::{Ctx, Function, IntoJs, Object, Promise, Result, TypedArray, convert::List};
use vaeljs_node_core::dgram::{self, Bound, DgramError, Permit, SocketTable};

use crate::native::{make_coded_error, new_null_proto_object, with_uint8_array_bytes_non_shared};
use crate::node_compat::throw_with_code;
use crate::reactor::{ByteReservation, CompletionQueue, HostReactor, JsOutcome, OpId};

const DGRAM_COMPLETION_CAP: usize = 8 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Default)]
pub(crate) struct DgramState {
    sockets: SocketTable<Arc<UdpSocket>>,
    driver: Option<Driver>,
}

impl DgramState {
    pub(crate) fn clear(&mut self) {
        self.sockets.clear();
        self.driver = None; // stop and join before clearing the completion queue
    }
}

enum Request {
    Receive,
    Send(Vec<u8>, Option<SocketAddr>),
}

struct Job {
    socket_id: u32,
    op_id: OpId,
    socket: Arc<UdpSocket>,
    request: Request,
    permit: Option<Permit>,
}

enum Reply {
    Received(Vec<u8>, SocketAddr, ByteReservation),
    Sent(usize),
}

impl Job {
    fn poll(
        &self,
        completions: &Arc<CompletionQueue>,
        scratch: &mut [u8],
    ) -> Option<std::result::Result<Reply, DgramError>> {
        match &self.request {
            Request::Receive => match retry(self.socket.recv_from(scratch))? {
                Ok((size, peer)) => Some(dgram::check_payload(size).and_then(|()| {
                    let reservation = completions
                        .reserve_bytes_with_cap(size, DGRAM_COMPLETION_CAP)
                        .map_err(|_| DgramError::new("ENOBUFS", "UDP receive queue is full"))?;
                    Ok(Reply::Received(scratch[..size].to_vec(), peer, reservation))
                })),
                Err(error) => Some(Err(error)),
            },
            Request::Send(data, target) => {
                try_send(&self.socket, data, *target).map(|result| result.map(Reply::Sent))
            }
        }
    }
}

fn try_send(
    socket: &UdpSocket,
    data: &[u8],
    target: Option<SocketAddr>,
) -> Option<std::result::Result<usize, DgramError>> {
    retry(match target {
        Some(addr) => socket.send_to(data, addr),
        None => socket.send(data),
    })
}

fn retry<T>(result: io::Result<T>) -> Option<std::result::Result<T, DgramError>> {
    match result {
        Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => None,
        other => Some(other.map_err(DgramError::from)),
    }
}

fn complete(queue: &CompletionQueue, id: OpId, result: std::result::Result<Reply, DgramError>) {
    queue.push_resolve(
        id,
        Box::new(move |ctx| match result {
            Ok(Reply::Received(data, addr, reservation)) => {
                let bytes = TypedArray::<u8>::new(ctx.clone(), data)?;
                let reply = new_null_proto_object(ctx)?;
                reply.set("0", bytes)?;
                reply.set("1", address_value(ctx, addr)?)?;
                drop(reservation);
                Ok(JsOutcome::Resolve(reply.into_value()))
            }
            Ok(Reply::Sent(size)) => Ok(JsOutcome::Resolve((size as u32).into_js(ctx)?)),
            Err(err) => reject(ctx, err),
        }),
    );
}

fn reject<'js>(ctx: &Ctx<'js>, err: DgramError) -> Result<JsOutcome<'js>> {
    Ok(JsOutcome::Reject(make_coded_error(
        ctx,
        None,
        err.code,
        err.message,
    )?))
}

#[derive(Default)]
struct Jobs {
    stopped: bool,
    pending: Vec<Job>,
}

struct Driver {
    state: Arc<(Mutex<Jobs>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Driver {
    fn start(completions: Arc<CompletionQueue>) -> io::Result<Self> {
        let state = Arc::new((Mutex::new(Jobs::default()), Condvar::new()));
        let thread_state = state.clone();
        let thread = thread::Builder::new()
            .name("vaeljs-udp".into())
            .spawn(move || {
                let (lock, wake) = &*thread_state;
                let mut scratch = vec![0; dgram::RECV_CAPACITY];
                let mut jobs = lock.lock().unwrap_or_else(|err| err.into_inner());
                while !jobs.stopped {
                    jobs.pending.retain_mut(|job| {
                        if let Some(result) = job.poll(&completions, &mut scratch) {
                            drop(job.permit.take());
                            complete(&completions, job.op_id, result);
                            false
                        } else {
                            true
                        }
                    });
                    jobs = if jobs.pending.is_empty() {
                        wake.wait(jobs).unwrap_or_else(|err| err.into_inner())
                    } else {
                        wake.wait_timeout(jobs, POLL_INTERVAL)
                            .unwrap_or_else(|err| err.into_inner())
                            .0
                    };
                }
            })?;
        Ok(Self {
            state,
            thread: Some(thread),
        })
    }

    fn submit(&self, job: Job) {
        let (lock, wake) = &*self.state;
        lock.lock()
            .unwrap_or_else(|err| err.into_inner())
            .pending
            .push(job);
        wake.notify_one();
    }

    fn close(&self, id: u32, completions: &CompletionQueue) {
        let mut jobs = self.state.0.lock().unwrap_or_else(|err| err.into_inner());
        jobs.pending.retain(|job| {
            if job.socket_id == id {
                complete(completions, job.op_id, Err(DgramError::closed()));
                false
            } else {
                true
            }
        });
        self.state.1.notify_one();
    }

    fn reassociate<T>(
        &self,
        id: u32,
        completions: &CompletionQueue,
        change: impl FnOnce() -> T,
    ) -> T {
        // Hold the same lock as poll() across the kernel peer change, including
        // any rebind after AF_UNSPEC. Pending sends must never see the new peer.
        let mut jobs = self.state.0.lock().unwrap_or_else(|err| err.into_inner());
        jobs.pending.retain_mut(|job| {
            if job.socket_id == id && matches!(job.request, Request::Send(..)) {
                drop(job.permit.take());
                complete(
                    completions,
                    job.op_id,
                    Err(DgramError::new(
                        "ERR_SOCKET_DGRAM_NOT_CONNECTED",
                        "UDP peer changed before the send",
                    )),
                );
                false
            } else {
                true
            }
        });
        change()
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let (lock, wake) = &*self.state;
        {
            let mut jobs = lock.lock().unwrap_or_else(|err| err.into_inner());
            jobs.stopped = true;
            jobs.pending.clear();
        }
        wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

type Reactor = Rc<RefCell<HostReactor>>;
type Config = List<(bool, bool, u32, u32)>;

fn address_value<'js>(ctx: &Ctx<'js>, addr: SocketAddr) -> Result<Object<'js>> {
    let info = new_null_proto_object(ctx)?;
    let (address, family, port) = dgram::address_parts(addr);
    info.set("0", address)?;
    info.set("1", family)?;
    info.set("2", port)?;
    Ok(info)
}

fn pending<'js>(ctx: &Ctx<'js>, reactor: &mut HostReactor) -> Result<(OpId, Object<'js>)> {
    let out = new_null_proto_object(ctx)?;
    let (op_id, promise): (_, Promise<'js>) = reactor.create_promise(ctx, false, None)?;
    if let Err(error) = out
        .set("0", promise)
        .and_then(|()| out.set("1", op_id as f64))
    {
        reactor.cancel_op(op_id);
        return Err(error);
    }
    Ok((op_id, out))
}

fn as_js<T>(ctx: &Ctx<'_>, result: std::result::Result<T, DgramError>) -> Result<T> {
    result.map_err(|err| throw_with_code(ctx, None, Some(err.code), err.message))
}

fn submit<'js>(
    ctx: &Ctx<'js>,
    reactor: &mut HostReactor,
    id: u32,
    socket: Arc<UdpSocket>,
    request: Request,
    permit: Permit,
) -> Result<Object<'js>> {
    let completions = reactor.completions_handle();
    if reactor.dgram.driver.is_none() {
        reactor.dgram.driver = Some(as_js(
            ctx,
            Driver::start(completions).map_err(DgramError::from),
        )?);
    }
    let (op_id, result) = pending(ctx, reactor)?;
    reactor
        .dgram
        .driver
        .as_ref()
        .expect("driver was started")
        .submit(Job {
            socket_id: id,
            op_id,
            socket,
            request,
            permit: Some(permit),
        });
    Ok(result)
}

fn lookup<'js>(
    ctx: Ctx<'js>,
    reactor: &mut HostReactor,
    id: u32,
    name: String,
    ipv6: bool,
) -> Result<Object<'js>> {
    let lookup = as_js(
        &ctx,
        reactor
            .dgram
            .sockets
            .get(id)
            .and_then(|entry| entry.admit_lookup()),
    )?;
    let (op_id, result) = pending(&ctx, reactor)?;
    let completions = reactor.completions_handle();
    // Only the finite OS resolver call uses the shared pool. UDP readiness
    // never holds a generic worker or puts a socket in a blocking syscall.
    let job = Box::new(move || {
        let addr = lookup.resolve(&name, ipv6);
        completions.push_resolve(
            op_id,
            Box::new(move |ctx| match addr {
                Ok(addr) => Ok(JsOutcome::Resolve(addr.into_js(ctx)?)),
                Err(error) => reject(ctx, error),
            }),
        );
    });
    if reactor.spawn_worker(job).is_err() {
        reactor.cancel_op(op_id);
        return as_js(
            &ctx,
            Err(DgramError::new(
                "EAGAIN",
                "UDP resolver queue is unavailable",
            )),
        );
    }
    Ok(result)
}

pub(super) fn install<'js>(ctx: &Ctx<'js>, host: &Object<'js>, reactor: &Reactor) -> Result<()> {
    if !reactor.borrow().allow_host_workers() {
        return Ok(());
    }
    macro_rules! bind {
        ($name:literal, |$r:ident $(, $arg:ident : $ty:ty)*| $body:expr) => {{
            let reactor = reactor.clone();
            host.set($name, Function::new(ctx.clone(), move |$($arg: $ty),*| {
                let $r = &mut *reactor.borrow_mut();
                $body
            })?)?;
        }};
    }
    bind!("dgramCreate", |r, ctx: Ctx<'js>, ipv6: bool| {
        as_js(&ctx, r.dgram.sockets.create(ipv6))
    });
    bind!("dgramClose", |r, id: u32| {
        r.dgram.sockets.remove(id);
        if let Some(driver) = &r.dgram.driver {
            driver.close(id, &r.completions_handle());
        }
    });
    host.set(
        "dgramIpFamily",
        Function::new(ctx.clone(), |host: String| {
            dgram::numeric_address(&host, 0).map_or(0, |addr| if addr.is_ipv6() { 6 } else { 4 })
        })?,
    )?;
    bind!("dgramLookup", |r,
                          ctx: Ctx<'js>,
                          id: u32,
                          host: String,
                          ipv6: bool| {
        lookup(ctx, r, id, host, ipv6)
    });
    bind!("dgramBind", |r,
                        ctx: Ctx<'js>,
                        id: u32,
                        name: String,
                        port: u16,
                        config: Config| {
        let List((reuse, only_v6, recv, send)) = config;
        let entry = as_js(&ctx, r.dgram.sockets.get_mut(id))?;
        if entry.bound.is_some() {
            return as_js(
                &ctx,
                Err(DgramError::new(
                    "ERR_SOCKET_ALREADY_BOUND",
                    "UDP socket is already bound",
                )),
            );
        }
        let addr = as_js(&ctx, dgram::address(&name, port, entry.ipv6))?;
        let (socket, local) = as_js(&ctx, dgram::bind(addr, reuse, only_v6, recv, send))?;
        entry.bound = Some(Bound {
            socket: Arc::new(socket),
            local,
        });
        Ok(())
    });
    bind!("dgramAddress", |r, ctx: Ctx<'js>, id: u32| {
        let entry = as_js(&ctx, r.dgram.sockets.get(id))?;
        let bound = as_js(&ctx, entry.bound())?;
        let local = as_js(&ctx, bound.socket.local_addr().map_err(DgramError::from))?;
        address_value(&ctx, local)
    });
    bind!("dgramConnect", |r,
                           ctx: Ctx<'js>,
                           id: u32,
                           name: String,
                           port: u16| {
        let entry = as_js(&ctx, r.dgram.sockets.get(id))?;
        let addr = as_js(&ctx, dgram::address(&name, port, entry.ipv6))?;
        let bound = as_js(&ctx, entry.bound())?;
        let connect = || bound.socket.connect(addr).map_err(DgramError::from);
        let result = match &r.dgram.driver {
            Some(driver) => driver.reassociate(id, &r.completions_handle(), connect),
            None => connect(),
        };
        as_js(&ctx, result)?;
        let peer = as_js(&ctx, bound.socket.peer_addr().map_err(DgramError::from))?;
        address_value(&ctx, peer)
    });
    bind!("dgramDisconnect", |r, ctx: Ctx<'js>, id: u32| {
        let entry = as_js(&ctx, r.dgram.sockets.get(id))?;
        let bound = as_js(&ctx, entry.bound())?;
        let disconnect = || dgram::disconnect(&dgram::socket_ref(&*bound.socket), bound.local);
        as_js(
            &ctx,
            match &r.dgram.driver {
                Some(driver) => driver.reassociate(id, &r.completions_handle(), disconnect),
                None => disconnect(),
            },
        )
    });
    bind!("dgramOption", |r,
                          ctx: Ctx<'js>,
                          id: u32,
                          option: String,
                          value: u32| {
        let entry = as_js(&ctx, r.dgram.sockets.get(id))?;
        let socket = &as_js(&ctx, entry.bound())?.socket;
        as_js(
            &ctx,
            dgram::socket_option(&dgram::socket_ref(&**socket), entry.ipv6, &option, value),
        )
    });
    bind!(
        "dgramMembership",
        |r, ctx: Ctx<'js>, id: u32, group: String, interface: String, join: bool| {
            let entry = as_js(&ctx, r.dgram.sockets.get(id))?;
            let socket = &as_js(&ctx, entry.bound())?.socket;
            as_js(
                &ctx,
                dgram::membership(
                    &dgram::socket_ref(&**socket),
                    entry.ipv6,
                    &group,
                    &interface,
                    join,
                ),
            )
        }
    );
    bind!("dgramRecv", |r, ctx: Ctx<'js>, id: u32| {
        let entry = as_js(&ctx, r.dgram.sockets.get(id))?;
        let socket = as_js(&ctx, entry.bound())?.socket.clone();
        let permit = as_js(&ctx, entry.admit_recv())?;
        submit(&ctx, r, id, socket, Request::Receive, permit)
    });
    bind!("dgramSend", |r,
                        ctx: Ctx<'js>,
                        id: u32,
                        data: TypedArray<'js, u8>,
                        name: String,
                        port: u16| {
        let entry = as_js(&ctx, r.dgram.sockets.get(id))?;
        let socket = as_js(&ctx, entry.bound())?.socket.clone();
        let permit = as_js(&ctx, entry.admit_send())?;
        let target = if name.is_empty() {
            None
        } else {
            Some(as_js(&ctx, dgram::address(&name, port, entry.ipv6))?)
        };
        enum SendOutcome {
            Sent(usize),
            Retry(Vec<u8>),
        }
        let outcome = with_uint8_array_bytes_non_shared(
            &ctx,
            data.as_value(),
            "UDP payload must be a non-shared Uint8Array",
            |bytes| {
                Ok(dgram::check_payload(bytes.len()).and_then(|()| {
                    // Try on this turn; only backpressure needs a driver job and a copy.
                    match try_send(&socket, bytes, target) {
                        Some(result) => result.map(SendOutcome::Sent),
                        None => Ok(SendOutcome::Retry(bytes.to_vec())),
                    }
                }))
            },
        )?;
        match as_js(&ctx, outcome)? {
            SendOutcome::Sent(size) => (size as u32).into_js(&ctx),
            SendOutcome::Retry(data) => {
                submit(&ctx, r, id, socket, Request::Send(data, target), permit)
                    .map(Object::into_value)
            }
        }
    });
    bind!("dgramSetRef", |r, id: f64, refed: bool| {
        r.set_op_unref(id as OpId, !refed);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reassociation_flushes_blocked_sends_but_not_receives() {
        // Hold a queued send without relying on OS socket-buffer saturation.
        let driver = Driver {
            state: Arc::new((Mutex::new(Jobs::default()), Condvar::new())),
            thread: None,
        };
        let completions = CompletionQueue::new();
        let mut sockets = SocketTable::<()>::default();
        let id = sockets.create(false).unwrap();
        let entry = sockets.get(id).unwrap();
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        driver.submit(Job {
            socket_id: id,
            op_id: 1,
            socket: socket.clone(),
            request: Request::Send(vec![b'a'], None),
            permit: Some(entry.admit_send().unwrap()),
        });
        driver.submit(Job {
            socket_id: id,
            op_id: 2,
            socket,
            request: Request::Receive,
            permit: Some(entry.admit_recv().unwrap()),
        });

        driver.reassociate(id, &completions, || {
            assert!(entry.admit_send().is_ok());
            assert!(entry.admit_recv().is_err());
        });
        let jobs = driver.state.0.lock().unwrap();
        assert_eq!(jobs.pending.len(), 1);
        assert!(matches!(jobs.pending[0].request, Request::Receive));
        assert_eq!(completions.pop_all().len(), 1);
    }
}
