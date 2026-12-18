//! Native `vael:ssh` bindings for QuickJS.
//!
//! All core SSH transport, mandatory host-key / `known_hosts` verification,
//! credential validation & `Zeroizing` wiping, bounded deadlines, handle
//! lifecycle, and `VAEL_SSH_*` error codes live in [`vaeljs_std::ssh`]. This
//! module builds one frozen registry object per context with the exports in
//! [`vaeljs_std::ssh::EXPORTS`] and shares that exact `connect` and `connectSync`
//! function across `Vael.getBuiltInModule("vael:ssh")` and
//! `import ... from "vael:ssh"`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rquickjs::{
    Array, Class, Constructor, Ctx, Exception, Function, JsLifetime, Object, Persistent, Result,
    TypedArray, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::{Rest, This},
    module::ModuleDef,
    object::{Accessor, Property},
    qjs,
};
use vaeljs_std::ssh::{
    AuthConfig, ConnectOptions, Connection, DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_EXEC_TIMEOUT_MS,
    DEFAULT_SFTP_MAX_BYTES, DEFAULT_SFTP_TIMEOUT_MS, ExecOutput, HARD_MAX_SFTP_BYTES, HostTrust,
    MAX_AGENT_SOCKET_BYTES, MAX_COMMAND_BYTES, MAX_CONNECT_TIMEOUT_MS, MAX_EXEC_TIMEOUT_MS,
    MAX_HOST_BYTES, MAX_HOST_KEY_BYTES, MAX_KNOWN_HOSTS_BYTES, MAX_OPEN_CONNECTIONS,
    MAX_OUTPUT_BYTES, MAX_PASSPHRASE_BYTES, MAX_PASSWORD_BYTES, MAX_PRIVATE_KEY_BYTES,
    MAX_SFTP_DIR_ENTRIES, MAX_SFTP_PATH_BYTES, MAX_SFTP_TIMEOUT_MS, MAX_USERNAME_BYTES,
    SftpDirEntry, SftpStat, SftpTransferOptions, SftpTransferResult, ShutdownHandle, SshError,
    Zeroizing, validate_host, validate_username,
};

use crate::native::{
    catch_to_rejected_promise, define_own_method, define_own_prop, freeze_native, make_coded_error,
    parse_options, resolved_promise, set_null_proto, throw_coded_error, with_uint8_array_bytes,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::reactor::{CancelHandle, JsOutcome, WorkerPool};

/// Creates the frozen public registry object for `vael:ssh`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    define_own_method(
        ctx,
        &object,
        "connect",
        Function::new(ctx.clone(), connect_async)?,
        1,
    )?;
    define_own_method(
        ctx,
        &object,
        "connectSync",
        Function::new(ctx.clone(), connect_sync)?,
        1,
    )?;
    define_own_prop(ctx, &object, "MAX_COMMAND_BYTES", MAX_COMMAND_BYTES as f64)?;
    define_own_prop(ctx, &object, "MAX_OUTPUT_BYTES", MAX_OUTPUT_BYTES as f64)?;
    define_own_prop(
        ctx,
        &object,
        "DEFAULT_CONNECT_TIMEOUT_MS",
        DEFAULT_CONNECT_TIMEOUT_MS as f64,
    )?;
    define_own_prop(
        ctx,
        &object,
        "DEFAULT_EXEC_TIMEOUT_MS",
        DEFAULT_EXEC_TIMEOUT_MS as f64,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

struct SshConnectionBrand {
    id: u32,
}

impl<'js> Trace<'js> for SshConnectionBrand {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for SshConnectionBrand {
    type Changed<'to> = SshConnectionBrand;
}

impl<'js> JsClass<'js> for SshConnectionBrand {
    const NAME: &'static str = "SshConnection";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

struct SftpBrand<'js>(Object<'js>);

impl<'js> Trace<'js> for SftpBrand<'js> {
    fn trace<'a>(&self, tracer: Tracer<'a, 'js>) {
        self.0.trace(tracer);
    }
}

unsafe impl<'js> JsLifetime<'js> for SftpBrand<'js> {
    type Changed<'to> = SftpBrand<'to>;
}

impl<'js> JsClass<'js> for SftpBrand<'js> {
    const NAME: &'static str = "SshSftp";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

/// Context-local `FinalizationRegistry` wiring for abandoned `SshConnection`
/// handles when QuickJS exposes `FinalizationRegistry`.
pub(super) struct SshGcRegistry {
    registry: Persistent<Object<'static>>,
    register: Persistent<Function<'static>>,
    unregister: Persistent<Function<'static>>,
    tokens: RefCell<BTreeMap<u32, Persistent<Object<'static>>>>,
}

pub(super) fn init_gc_registry<'js>(ctx: &Ctx<'js>) -> Result<Option<SshGcRegistry>> {
    let Some((fr_ctor, register_fn, unregister_fn)) = super::vael::ssh_fr_handles(ctx)? else {
        return Ok(None);
    };
    let cleanup_fn = Function::new(ctx.clone(), |ctx: Ctx<'js>, id: u32| -> Result<()> {
        if let Some(state) = ctx.userdata::<super::vael::VaelState>() {
            if let Some(ref gc) = *state.ssh_gc.borrow() {
                gc.tokens.borrow_mut().remove(&id);
            }
            state.ssh_state.borrow_mut().close(id);
        }
        Ok(())
    })?;
    let make_registry: Function<'js> = ctx.eval("(Ctor, cb) => new Ctor(cb)")?;
    let registry_obj: Object<'js> = make_registry.call((fr_ctor, cleanup_fn))?;
    Ok(Some(SshGcRegistry {
        registry: Persistent::save(ctx, registry_obj),
        register: register_fn,
        unregister: unregister_fn,
        tokens: RefCell::new(BTreeMap::new()),
    }))
}

fn register_gc<'js>(ctx: &Ctx<'js>, conn: &Object<'js>, id: u32) -> Result<()> {
    let Some(state) = ctx.userdata::<super::vael::VaelState>() else {
        return Ok(());
    };
    let gc_borrow = state.ssh_gc.borrow();
    let Some(ref gc) = *gc_borrow else {
        return Ok(());
    };
    let token = Object::new(ctx.clone())?;
    set_null_proto(ctx, &token)?;
    let registry = gc.registry.clone().restore(ctx)?;
    let register = gc.register.clone().restore(ctx)?;
    register.call::<_, Value<'js>>((This(registry), conn.clone(), id, token.clone()))?;
    gc.tokens
        .borrow_mut()
        .insert(id, Persistent::save(ctx, token));
    Ok(())
}

fn unregister_gc(ctx: &Ctx<'_>, id: u32) {
    let Some(state) = ctx.userdata::<super::vael::VaelState>() else {
        return;
    };
    let gc_borrow = state.ssh_gc.borrow();
    let Some(ref gc) = *gc_borrow else {
        return;
    };
    let Some(token) = gc.tokens.borrow_mut().remove(&id) else {
        return;
    };
    if let (Ok(registry), Ok(unregister), Ok(token_obj)) = (
        gc.registry.clone().restore(ctx),
        gc.unregister.clone().restore(ctx),
        token.restore(ctx),
    ) {
        let _ = unregister.call::<_, Value<'_>>((This(registry), token_obj));
    }
}

fn close_and_unregister_ssh(ctx: &Ctx<'_>, id: u32) -> Result<()> {
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state.ssh_state.borrow_mut().close(id);
    }
    unregister_gc(ctx, id);
    Ok(())
}

struct SshSlotGuard<'a, 'js> {
    ctx: &'a Ctx<'js>,
    id: Option<u32>,
}

impl Drop for SshSlotGuard<'_, '_> {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let _ = close_and_unregister_ssh(self.ctx, id);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
const MAX_SSH_WORKERS: usize = 16;

struct SlotReservation {
    open_connections: Option<Arc<AtomicUsize>>,
}

impl SlotReservation {
    fn reserve(open_connections: &Arc<AtomicUsize>) -> std::result::Result<Self, SshError> {
        open_connections
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_OPEN_CONNECTIONS).then_some(current + 1)
            })
            .map_err(|_| SshError::limit("too many open SSH connections"))?;
        Ok(Self {
            open_connections: Some(Arc::clone(open_connections)),
        })
    }

    fn disarm(mut self) -> Arc<AtomicUsize> {
        self.open_connections
            .take()
            .expect("SlotReservation disarmed more than once")
    }
}

impl Drop for SlotReservation {
    fn drop(&mut self) {
        if let Some(open_connections) = self.open_connections.take() {
            open_connections.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

struct SshConnInner {
    conn: Mutex<Option<Connection>>,
    shutdown: ShutdownHandle,
    closed: AtomicBool,
    in_flight: AtomicBool,
    open_slot_held: AtomicBool,
    open_connections: Arc<AtomicUsize>,
}

impl SshConnInner {
    fn new(conn: Connection, open_connections: Arc<AtomicUsize>) -> Self {
        let shutdown = conn.shutdown_handle();
        Self {
            conn: Mutex::new(Some(conn)),
            shutdown,
            closed: AtomicBool::new(false),
            in_flight: AtomicBool::new(false),
            open_slot_held: AtomicBool::new(true),
            open_connections,
        }
    }

    fn close_abortive(&self) {
        self.closed.store(true, Ordering::Release);
        self.shutdown.shutdown();
        if self.open_slot_held.swap(false, Ordering::AcqRel) {
            self.open_connections.fetch_sub(1, Ordering::AcqRel);
        }
        if let Ok(mut guard) = self.conn.try_lock() {
            drop(guard.take());
        }
    }
}

struct InFlightGuard {
    inner: Arc<SshConnInner>,
}

impl InFlightGuard {
    fn acquire(inner: &Arc<SshConnInner>) -> std::result::Result<Self, (SshError, bool)> {
        if inner
            .in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return if inner.closed.load(Ordering::Acquire) {
                Err((SshError::Closed, true))
            } else {
                Err((SshError::busy(), false))
            };
        }
        let guard = Self {
            inner: Arc::clone(inner),
        };
        if inner.closed.load(Ordering::Acquire) {
            drop(guard);
            return Err((SshError::Closed, true));
        }
        Ok(guard)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.inner.in_flight.store(false, Ordering::Release);
    }
}

struct PanicCloseGuard<'a> {
    inner: &'a Arc<SshConnInner>,
}

impl Drop for PanicCloseGuard<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let mut guard = self
                .inner
                .conn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = None;
            drop(guard);
            self.inner.close_abortive();
        }
    }
}

fn operation_timed_out(timed_out: Option<&AtomicBool>) -> bool {
    timed_out.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn run_on_connection<R>(
    inner: &Arc<SshConnInner>,
    _in_flight: &InFlightGuard,
    timed_out: Option<&AtomicBool>,
    op: impl FnOnce(&mut Connection) -> std::result::Result<R, SshError>,
) -> std::result::Result<R, (SshError, bool)> {
    let _panic_guard = PanicCloseGuard { inner };
    // A queued watchdog abort removes the connection and would otherwise
    // surface as `Closed`. Check the operation flag first so `exec` reports
    // `VAEL_SSH_TIMEOUT`.
    if operation_timed_out(timed_out) {
        return Err((SshError::Timeout, true));
    }
    let Ok(mut guard) = inner.conn.lock() else {
        if operation_timed_out(timed_out) {
            return Err((SshError::Timeout, true));
        }
        inner.close_abortive();
        return Err((SshError::Closed, true));
    };
    let Some(conn) = guard.as_mut() else {
        drop(guard);
        if operation_timed_out(timed_out) {
            return Err((SshError::Timeout, true));
        }
        inner.close_abortive();
        return Err((SshError::Closed, true));
    };
    let op_res = op(conn);
    let conn_closed = conn.is_closed();
    let abort_closed = inner.closed.load(Ordering::Acquire);
    if conn_closed || abort_closed {
        *guard = None;
    }
    drop(guard);
    let post_abort_closed = inner.closed.load(Ordering::Acquire);
    if post_abort_closed
        && !conn_closed
        && !abort_closed
        && let Ok(mut g) = inner.conn.lock()
    {
        *g = None;
    }
    if conn_closed || abort_closed || post_abort_closed {
        inner.close_abortive();
    }
    let watchdog = operation_timed_out(timed_out);
    match op_res {
        Ok(val) => Ok(val),
        Err(err) => {
            // A watchdog abort closes the socket and surfaces as `Closed`.
            // The caller that armed the deadline distinguishes that from a
            // real close via `timed_out` and reports `VAEL_SSH_TIMEOUT`.
            if watchdog && (abort_closed || post_abort_closed || matches!(err, SshError::Closed)) {
                Err((SshError::Timeout, true))
            } else if abort_closed || post_abort_closed {
                Err((SshError::Closed, true))
            } else {
                Err((err, conn_closed))
            }
        }
    }
}

/// Per-runtime SSH connection table and bounded blocking worker pool.
pub(super) struct LiteSshState {
    open_connections: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    next_id: u32,
    connections: BTreeMap<u32, Arc<SshConnInner>>,
    #[cfg(not(target_arch = "wasm32"))]
    pool: Option<WorkerPool>,
}

impl LiteSshState {
    /// Creates an empty SSH state with zero open connections and no spawned workers.
    pub(super) fn new() -> Self {
        Self {
            open_connections: Arc::new(AtomicUsize::new(0)),
            cancelled: Arc::new(AtomicBool::new(false)),
            next_id: 1,
            connections: BTreeMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            pool: None,
        }
    }

    fn reserve_slot(&self) -> std::result::Result<SlotReservation, SshError> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(SshError::Closed);
        }
        SlotReservation::reserve(&self.open_connections)
    }

    fn insert_connection(&mut self, conn: Connection, reservation: SlotReservation) -> u32 {
        let open_connections = reservation.disarm();
        let inner = Arc::new(SshConnInner::new(conn, open_connections));
        loop {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);
            if let std::collections::btree_map::Entry::Vacant(entry) = self.connections.entry(id) {
                entry.insert(inner);
                return id;
            }
        }
    }

    fn acquire_op(
        &mut self,
        id: u32,
    ) -> std::result::Result<(Arc<SshConnInner>, InFlightGuard), (SshError, bool)> {
        let Some(inner) = self.connections.get(&id).cloned() else {
            return Err((SshError::Closed, true));
        };
        if inner.closed.load(Ordering::Acquire) {
            self.connections.remove(&id);
            return Err((SshError::Closed, true));
        }
        match InFlightGuard::acquire(&inner) {
            Ok(guard) => Ok((inner, guard)),
            Err((err, closed)) => {
                if closed {
                    self.connections.remove(&id);
                }
                Err((err, closed))
            }
        }
    }

    fn is_open(&self, id: u32) -> bool {
        self.connections
            .get(&id)
            .is_some_and(|inner| !inner.closed.load(Ordering::Acquire))
    }

    pub(super) fn close(&mut self, id: u32) -> bool {
        let Some(inner) = self.connections.remove(&id) else {
            return false;
        };
        inner.close_abortive();
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn spawn_worker(&mut self, job: Box<dyn FnOnce() + Send>) -> std::result::Result<(), SshError> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(SshError::Closed);
        }
        if self.pool.is_none() {
            let pool =
                WorkerPool::spawn_named("vael-lite-ssh", MAX_SSH_WORKERS, MAX_OPEN_CONNECTIONS)
                    .map_err(|_| SshError::internal())?;
            self.pool = Some(pool);
        }
        let Some(pool) = self.pool.as_ref() else {
            return Err(SshError::internal());
        };
        pool.submit(job).map_err(|err| match err {
            crate::reactor::WorkerDispatchError::QueueFull => SshError::Timeout,
            crate::reactor::WorkerDispatchError::Closed => SshError::Closed,
        })
    }
}

impl Drop for LiteSshState {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        for inner in self.connections.values() {
            inner.close_abortive();
        }
        self.connections.clear();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(mut pool) = self.pool.take() {
            pool.shutdown();
        }
    }
}

fn symbol_dispose<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    super::vael::symbol_dispose(ctx)
}

fn symbol_async_dispose<'js>(ctx: &Ctx<'js>) -> Result<Option<Value<'js>>> {
    super::vael::symbol_async_dispose(ctx)
}

/// Creates the frozen `SshConnection` prototype carrying `[Symbol.dispose]`
/// and `[Symbol.asyncDispose]`.
pub(super) fn connection_proto<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let proto = Object::new(ctx.clone())?;
    let dispose_sym = symbol_dispose(ctx)?;
    let dispose_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>| -> Result<()> {
            let cls = this
                .0
                .as_object()
                .and_then(Class::<SshConnectionBrand>::from_object)
                .ok_or_else(|| Exception::throw_type(&ctx, "SshConnection expected"))?;
            let id = cls.borrow().id;
            close_and_unregister_ssh(&ctx, id)
        },
    )?
    .with_length(0)?;
    let atom = rquickjs::Atom::from_value(ctx.clone(), &dispose_sym)?;
    proto.prop(atom, Property::from(dispose_fn))?;

    if let Some(async_dispose_sym) = symbol_async_dispose(ctx)? {
        let async_dispose_fn = Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, this: This<Value<'js>>| -> Result<Value<'js>> {
                catch_to_rejected_promise(&ctx, |ctx| {
                    let cls = this
                        .0
                        .as_object()
                        .and_then(Class::<SshConnectionBrand>::from_object)
                        .ok_or_else(|| Exception::throw_type(ctx, "SshConnection expected"))?;
                    let id = cls.borrow().id;
                    close_and_unregister_ssh(ctx, id)?;
                    resolved_promise(ctx, Value::new_undefined(ctx.clone()))
                })
            },
        )?
        .with_length(0)?;
        let atom = rquickjs::Atom::from_value(ctx.clone(), &async_dispose_sym)?;
        proto.prop(atom, Property::from(async_dispose_fn))?;
    }

    let exec_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| {
            let id = connection_id(&ctx, &this.0)?;
            exec_connection_async(&ctx, id, args)
        },
    )?
    .with_name("exec")?
    .with_length(1)?;
    let exec_sync_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| {
            let id = connection_id(&ctx, &this.0)?;
            exec_connection(&ctx, id, args)
        },
    )?
    .with_name("execSync")?
    .with_length(1)?;
    let close_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| {
            let id = connection_id(&ctx, &this.0)?;
            close_connection_async(&ctx, id, args)
        },
    )?
    .with_name("close")?
    .with_length(0)?;
    let close_sync_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| {
            let id = connection_id(&ctx, &this.0)?;
            close_connection(&ctx, id, args)
        },
    )?
    .with_name("closeSync")?
    .with_length(0)?;
    proto.prop("exec", Property::from(exec_fn).enumerable().configurable())?;
    proto.prop(
        "execSync",
        Property::from(exec_sync_fn).enumerable().configurable(),
    )?;
    proto.prop(
        "close",
        Property::from(close_fn).enumerable().configurable(),
    )?;
    proto.prop(
        "closeSync",
        Property::from(close_sync_fn).enumerable().configurable(),
    )?;
    proto.prop(
        "closed",
        Accessor::from(|ctx: Ctx<'js>, this: This<Value<'js>>| -> Result<bool> {
            let id = connection_id(&ctx, &this.0)?;
            is_connection_closed(&ctx, id)
        })
        .configurable(),
    )?;
    proto.prop(
        "sftp",
        Accessor::from(
            |ctx: Ctx<'js>, this: This<Value<'js>>| -> Result<Object<'js>> {
                let id = connection_id(&ctx, &this.0)?;
                let object = this
                    .0
                    .as_object()
                    .ok_or_else(|| Exception::throw_type(&ctx, "SshConnection expected"))?;
                build_sftp_object(&ctx, id, object)
            },
        )
        .configurable(),
    )?;

    freeze_native(ctx, &proto)?;
    Ok(proto)
}

fn connection_id<'js>(ctx: &Ctx<'js>, this: &Value<'js>) -> Result<u32> {
    this.as_object()
        .and_then(Class::<SshConnectionBrand>::from_object)
        .map(|cls| cls.borrow().id)
        .ok_or_else(|| Exception::throw_type(ctx, "SshConnection expected"))
}

#[cfg(not(target_arch = "wasm32"))]
fn make_ssh_error<'js>(ctx: &Ctx<'js>, error: SshError) -> Result<Value<'js>> {
    make_coded_error(
        ctx,
        Some("SshError"),
        error.code().as_str(),
        &error.to_string(),
    )
}

fn throw_ssh_error(ctx: &Ctx<'_>, error: SshError) -> rquickjs::Error {
    throw_coded_error(
        ctx,
        Some("SshError"),
        error.code().as_str(),
        &error.to_string(),
    )
}

fn limit_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_ssh_error(
        ctx,
        SshError::limit("SSH data exceeds a documented size limit"),
    )
}

fn argument_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_ssh_error(ctx, SshError::argument("an SSH option is invalid"))
}

struct CStringGuard(*mut qjs::JSContext, *const std::ffi::c_char);

impl Drop for CStringGuard {
    fn drop(&mut self) {
        unsafe { qjs::JS_FreeCString(self.0, self.1) };
    }
}

fn read_string_inner<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max: usize,
    on_too_long: impl FnOnce(&Ctx<'js>) -> rquickjs::Error,
    convert: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let raw = ctx.as_raw().as_ptr();
    // A primitive string's own UTF-16 length is a lower bound on its UTF-8
    // length. Reject obviously oversized input before allocating a C string.
    let mut units = 0_i64;
    // SAFETY: The checked string lives in this context, and `units` is writable.
    if unsafe { qjs::JS_GetLength(raw, value.as_raw(), &mut units) } < 0 {
        return Err(rquickjs::Error::Exception);
    }
    if units as u64 > max as u64 {
        return Err(on_too_long(ctx));
    }
    let mut len: qjs::size_t = 0;
    let ptr = unsafe { qjs::JS_ToCStringLen2(raw, &mut len, value.as_raw(), false) };
    if ptr.is_null() {
        if ctx.has_exception() {
            return Err(rquickjs::Error::Exception);
        }
        return Err(throw_ssh_error(ctx, SshError::internal()));
    }
    let _guard = CStringGuard(raw, ptr);
    let byte_len = len as usize;
    if byte_len > max {
        return Err(on_too_long(ctx));
    }
    // SAFETY: `ptr` points to a NUL-terminated buffer of `byte_len` bytes valid
    // until `_guard` drops and calls `JS_FreeCString`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, byte_len) };
    let text = std::str::from_utf8(bytes).map_err(|_| argument_error(ctx))?;
    convert(text)
}

fn copy_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max: usize,
) -> Result<String> {
    read_string_inner(ctx, value, type_msg, max, limit_error, |text| {
        let mut out = String::new();
        out.try_reserve_exact(text.len())
            .map_err(|_| limit_error(ctx))?;
        out.push_str(text);
        Ok(out)
    })
}

fn require_string_arg<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> Result<()> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    Ok(())
}

fn read_sftp_path<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    on_too_long: fn(&Ctx<'js>) -> rquickjs::Error,
    invalid_reason: &'static str,
) -> Result<String> {
    let text = read_string_inner(
        ctx,
        value,
        type_msg,
        MAX_SFTP_PATH_BYTES,
        on_too_long,
        |text| {
            let mut out = String::new();
            out.try_reserve_exact(text.len())
                .map_err(|_| limit_error(ctx))?;
            out.push_str(text);
            Ok(out)
        },
    )?;
    if text.is_empty() || text.as_bytes().contains(&0) {
        return Err(throw_ssh_error(ctx, SshError::argument(invalid_reason)));
    }
    Ok(text)
}

fn copy_remote_path<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<String> {
    const REASON: &str =
        "remotePath must be a non-empty path of at most 4096 bytes without NUL bytes";
    read_sftp_path(
        ctx,
        value,
        "remotePath must be a string",
        |ctx| throw_ssh_error(ctx, SshError::argument(REASON)),
        REASON,
    )
}

fn copy_local_path<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<String> {
    read_sftp_path(
        ctx,
        value,
        "localPath must be a string",
        limit_error,
        "localPath must be a non-empty path without NUL bytes",
    )
}

fn optional_string<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    copy_string(ctx, value, type_msg, max).map(Some)
}

fn required_string<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<String> {
    optional_string(ctx, value, type_msg, max)?.ok_or_else(|| Exception::throw_type(ctx, type_msg))
}

fn optional_secret_string<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<Option<Zeroizing<String>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    read_string_inner(ctx, value, type_msg, max, limit_error, |text| {
        let mut out = Zeroizing::new(String::new());
        out.try_reserve_exact(text.len())
            .map_err(|_| limit_error(ctx))?;
        out.push_str(text);
        Ok(Some(out))
    })
}

// SSH byte inputs accept resizable-`ArrayBuffer` views at their live
// length (detached/out-of-bounds views still throw via the resolver's
// C-API check) — unlike `with_uint8_array_bytes_non_shared`, whose
// blanket resizable rejection would break RAB-backed keys/commands.
// The slice is only copied here; no JS executes while it is alive.
// Failures are reported as this pure-Rust error from inside the
// callback so the `&[u8]` borrow ends completely (when
// `with_uint8_array_bytes` returns) BEFORE any JS error is constructed
// afterwards — QuickJS allocation while a resizable backing store is
// borrowed could resize/detach it and invalidate the slice.
enum CopyBytesError {
    TooLarge,
    AllocFailed,
}

fn copy_bytes<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max: usize,
) -> Result<Vec<u8>> {
    let copied = with_uint8_array_bytes(ctx, value, type_msg, |slice| {
        if slice.len() > max {
            return Ok(Err(CopyBytesError::TooLarge));
        }
        let mut out = Vec::new();
        if out.try_reserve_exact(slice.len()).is_err() {
            return Ok(Err(CopyBytesError::AllocFailed));
        }
        out.extend_from_slice(slice);
        Ok(Ok(out))
    })?;
    // The byte-slice borrow has ended: `with_uint8_array_bytes` has
    // returned. Only now is it safe to construct the JS error.
    match copied {
        Ok(bytes) => Ok(bytes),
        Err(CopyBytesError::TooLarge | CopyBytesError::AllocFailed) => Err(limit_error(ctx)),
    }
}

fn optional_bytes<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<Option<Vec<u8>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    copy_bytes(ctx, value, type_msg, max).map(Some)
}

fn optional_secret_bytes<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    // As in `copy_bytes`: return a pure-Rust error from inside the
    // callback and construct the JS error only after
    // `with_uint8_array_bytes` has returned and the borrow has ended.
    let copied = with_uint8_array_bytes(ctx, value, type_msg, |slice| {
        if slice.len() > max {
            return Ok(Err(CopyBytesError::TooLarge));
        }
        let mut out = Zeroizing::new(Vec::new());
        if out.try_reserve_exact(slice.len()).is_err() {
            return Ok(Err(CopyBytesError::AllocFailed));
        }
        out.extend_from_slice(slice);
        Ok(Ok(Some(out)))
    })?;
    match copied {
        Ok(secret) => Ok(secret),
        Err(CopyBytesError::TooLarge | CopyBytesError::AllocFailed) => Err(limit_error(ctx)),
    }
}

fn optional_bool<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    default: bool,
    type_msg: &str,
) -> Result<bool> {
    let Some(value) = value else {
        return Ok(default);
    };
    if value.is_undefined() {
        return Ok(default);
    }
    value
        .as_bool()
        .ok_or_else(|| Exception::throw_type(ctx, type_msg))
}

fn optional_int_range<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    default: u64,
    min: u64,
    max: u64,
    name: &str,
) -> Result<u64> {
    let Some(value) = value else {
        return Ok(default);
    };
    if value.is_undefined() {
        return Ok(default);
    }
    if !value.is_number() {
        return Err(Exception::throw_type(
            ctx,
            &format!("{name} must be a number"),
        ));
    }
    let Some(num) = value.as_number() else {
        return Err(Exception::throw_type(
            ctx,
            &format!("{name} must be a number"),
        ));
    };
    if !num.is_finite() || num.fract() != 0.0 || num < min as f64 || num > max as f64 {
        return Err(Exception::throw_range(
            ctx,
            &format!("{name} must be an integer between {min} and {max}"),
        ));
    }
    Ok(num as u64)
}

fn optional_mode<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<Option<u32>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    optional_int_range(ctx, Some(value), 0, 0, 0o7777, "mode").map(|v| Some(v as u32))
}

#[derive(Default)]
struct RawConnectFields<'js> {
    host: Option<Value<'js>>,
    port: Option<Value<'js>>,
    username: Option<Value<'js>>,
    password: Option<Value<'js>>,
    private_key: Option<Value<'js>>,
    agent: Option<Value<'js>>,
    agent_socket: Option<Value<'js>>,
    passphrase: Option<Value<'js>>,
    host_key: Option<Value<'js>>,
    known_hosts: Option<Value<'js>>,
    connect_timeout_ms: Option<Value<'js>>,
    exec_timeout_ms: Option<Value<'js>>,
    sftp_timeout_ms: Option<Value<'js>>,
}

fn parse_connect_options<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<ConnectOptions> {
    if value.is_undefined() {
        return Err(Exception::throw_type(
            ctx,
            "connectSync takes one options object",
        ));
    }
    let mut fields = RawConnectFields::default();
    parse_options(
        ctx,
        Some(value),
        "connectSync takes one options object",
        |ctx, key, val| {
            match key {
                "host" => fields.host = Some(val.clone()),
                "port" => fields.port = Some(val.clone()),
                "username" => fields.username = Some(val.clone()),
                "password" => fields.password = Some(val.clone()),
                "privateKey" => fields.private_key = Some(val.clone()),
                "agent" => fields.agent = Some(val.clone()),
                "agentSocket" => fields.agent_socket = Some(val.clone()),
                "passphrase" => fields.passphrase = Some(val.clone()),
                "hostKey" => fields.host_key = Some(val.clone()),
                "knownHosts" => fields.known_hosts = Some(val.clone()),
                "connectTimeoutMs" => fields.connect_timeout_ms = Some(val.clone()),
                "execTimeoutMs" => fields.exec_timeout_ms = Some(val.clone()),
                "sftpTimeoutMs" => fields.sftp_timeout_ms = Some(val.clone()),
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        &format!("unknown SSH option `{key}`"),
                    ));
                }
            }
            Ok(())
        },
    )?;

    let host = required_string(
        ctx,
        fields.host.as_ref(),
        "host must be a string",
        MAX_HOST_BYTES,
    )?;
    validate_host(&host).map_err(|e| throw_ssh_error(ctx, e))?;
    let port = optional_int_range(ctx, fields.port.as_ref(), 22, 1, 65535, "port")? as u16;
    let username = required_string(
        ctx,
        fields.username.as_ref(),
        "username must be a string",
        MAX_USERNAME_BYTES,
    )?;
    validate_username(&username).map_err(|e| throw_ssh_error(ctx, e))?;

    let password = optional_secret_string(
        ctx,
        fields.password.as_ref(),
        "password must be a string",
        MAX_PASSWORD_BYTES,
    )?;
    let private_key = optional_secret_bytes(
        ctx,
        fields.private_key.as_ref(),
        "privateKey must be a Uint8Array",
        MAX_PRIVATE_KEY_BYTES,
    )?;
    let agent_explicit_false = fields
        .agent
        .as_ref()
        .is_some_and(|v| v.as_bool() == Some(false));
    let agent = optional_bool(ctx, fields.agent.as_ref(), false, "agent must be a boolean")?;
    let agent_socket = optional_string(
        ctx,
        fields.agent_socket.as_ref(),
        "agentSocket must be a string",
        MAX_AGENT_SOCKET_BYTES,
    )?;
    let passphrase = optional_secret_string(
        ctx,
        fields.passphrase.as_ref(),
        "passphrase must be a string",
        MAX_PASSPHRASE_BYTES,
    )?;
    if agent_explicit_false && agent_socket.is_some() {
        return Err(throw_ssh_error(ctx, SshError::AuthMethod));
    }
    let auth = AuthConfig::from_parts_with_agent_socket(
        password,
        private_key,
        agent,
        agent_socket,
        passphrase,
    )
    .map_err(|e| throw_ssh_error(ctx, e))?;

    let known_hosts = optional_string(
        ctx,
        fields.known_hosts.as_ref(),
        "knownHosts must be a string",
        MAX_KNOWN_HOSTS_BYTES,
    )?;
    let trust = if fields
        .host_key
        .as_ref()
        .is_some_and(|value| value.is_string())
    {
        if known_hosts.is_some() {
            return Err(throw_ssh_error(ctx, SshError::HostKeyRequired));
        }
        let text = required_string(
            ctx,
            fields.host_key.as_ref(),
            "hostKey must be a Uint8Array or string",
            MAX_HOST_KEY_BYTES,
        )?;
        HostTrust::host_key_text(&text).map_err(|e| throw_ssh_error(ctx, e))?
    } else {
        let host_key = optional_bytes(
            ctx,
            fields.host_key.as_ref(),
            "hostKey must be a Uint8Array or string",
            MAX_HOST_KEY_BYTES,
        )?;
        HostTrust::from_parts(host_key.as_deref(), known_hosts.as_deref())
            .map_err(|e| throw_ssh_error(ctx, e))?
    };

    let connect_timeout = Duration::from_millis(optional_int_range(
        ctx,
        fields.connect_timeout_ms.as_ref(),
        DEFAULT_CONNECT_TIMEOUT_MS,
        1,
        MAX_CONNECT_TIMEOUT_MS,
        "connectTimeoutMs",
    )?);
    let exec_timeout = Duration::from_millis(optional_int_range(
        ctx,
        fields.exec_timeout_ms.as_ref(),
        DEFAULT_EXEC_TIMEOUT_MS,
        1,
        MAX_EXEC_TIMEOUT_MS,
        "execTimeoutMs",
    )?);
    let sftp_timeout = Duration::from_millis(optional_int_range(
        ctx,
        fields.sftp_timeout_ms.as_ref(),
        DEFAULT_SFTP_TIMEOUT_MS,
        1,
        MAX_SFTP_TIMEOUT_MS,
        "sftpTimeoutMs",
    )?);

    Ok(ConnectOptions::new(host, port, username, auth, trust)
        .with_connect_timeout(connect_timeout)
        .with_exec_timeout(exec_timeout)
        .with_sftp_timeout(sftp_timeout)
        .with_connect_deadline(std::time::Instant::now() + connect_timeout))
}

fn connect_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        if args.0.len() != 1 {
            return Err(Exception::throw_type(
                ctx,
                "connect takes exactly one argument",
            ));
        }
        let options = parse_connect_options(ctx, &args.0[0])?;
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let reservation = state
            .ssh_state
            .borrow()
            .reserve_slot()
            .map_err(|e| throw_ssh_error(ctx, e))?;

        #[cfg(target_arch = "wasm32")]
        {
            let _ = (options, reservation);
            return Err(throw_ssh_error(ctx, SshError::internal()));
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let op_cancelled = Arc::new(AtomicBool::new(false));
            let state_cancelled = Arc::clone(&state.ssh_state.borrow().cancelled);
            let worker_cancelled = Arc::clone(&op_cancelled);
            let mut reactor = state.reactor.borrow_mut();
            let completions = reactor.completions_handle();
            let (op_id, promise) = reactor.create_promise(
                ctx,
                false,
                Some(CancelHandle::Flag(Arc::clone(&op_cancelled))),
            )?;
            drop(reactor);

            let dispatch_res = state.ssh_state.borrow_mut().spawn_worker(Box::new(move || {
                let res = vaeljs_std::ssh::connect_with_cancel(options, &worker_cancelled);
                completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| match res {
                        Ok(conn) => {
                            if worker_cancelled.load(Ordering::Acquire)
                                || state_cancelled.load(Ordering::Acquire)
                            {
                                drop(conn);
                                drop(reservation);
                                return Ok(JsOutcome::Reject(make_ssh_error(
                                    ctx,
                                    SshError::Closed,
                                )?));
                            }
                            let id = {
                                let state = ctx
                                    .userdata::<super::vael::VaelState>()
                                    .ok_or(rquickjs::Error::Unknown)?;
                                state
                                    .ssh_state
                                    .borrow_mut()
                                    .insert_connection(conn, reservation)
                            };
                            match build_connection_object(ctx, id) {
                                Ok(obj) => Ok(JsOutcome::Resolve(obj.into_value())),
                                Err(rquickjs::Error::Exception) if ctx.has_exception() => {
                                    Ok(JsOutcome::Reject(ctx.catch()))
                                }
                                Err(err) => Err(err),
                            }
                        }
                        Err(err) => {
                            drop(reservation);
                            Ok(JsOutcome::Reject(make_ssh_error(ctx, err)?))
                        }
                    }),
                );
            }));
            if let Err(err) = dispatch_res {
                let _ = state.reactor.borrow_mut().cancel_op(op_id);
                return Err(throw_ssh_error(ctx, err));
            }
            Ok(promise.into_value())
        }
    })
}

fn connect_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = args;
        return Err(throw_ssh_error(&ctx, SshError::internal()));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "connectSync takes exactly one argument",
        ));
    }
    let options = parse_connect_options(&ctx, &args.0[0])?;
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let reservation = state
        .ssh_state
        .borrow()
        .reserve_slot()
        .map_err(|e| throw_ssh_error(&ctx, e))?;
    let conn = vaeljs_std::ssh::connect(options).map_err(|e| throw_ssh_error(&ctx, e))?;
    let id = state
        .ssh_state
        .borrow_mut()
        .insert_connection(conn, reservation);
    build_connection_object(&ctx, id)
}

fn define_prop<'js>(
    object: &Object<'js>,
    key: &str,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    object.prop(
        key,
        Property::from(value).writable().enumerable().configurable(),
    )
}

fn define_sftp_method<'js, F, P>(
    ctx: &Ctx<'js>,
    sftp: &Object<'js>,
    name: &'static str,
    arity: usize,
    handler: F,
) -> Result<()>
where
    F: rquickjs::function::IntoJsFunc<'js, P> + 'js,
{
    let func = Function::new(ctx.clone(), handler)?
        .with_name(name)?
        .with_length(arity)?;
    define_prop(sftp, name, func)
}

fn build_sftp_object<'js>(ctx: &Ctx<'js>, id: u32, conn: &Object<'js>) -> Result<Object<'js>> {
    let sftp_cls = Class::instance(ctx.clone(), SftpBrand(conn.clone()))?;
    let sftp = (*sftp_cls).clone();
    set_null_proto(ctx, &sftp)?;
    for (name, write, text, asynchronous) in [
        ("readFile", false, false, true),
        ("readFileSync", false, false, false),
        ("readTextFile", false, true, true),
        ("readTextFileSync", false, true, false),
        ("writeFile", true, false, true),
        ("writeFileSync", true, false, false),
        ("writeTextFile", true, true, true),
        ("writeTextFileSync", true, true, false),
    ] {
        define_sftp_method(
            ctx,
            &sftp,
            name,
            1 + usize::from(write),
            move |ctx: Ctx<'js>, args| {
                let run = |ctx: &Ctx<'js>| {
                    let work = parse_memory_transfer(ctx, &args, write, text)?;
                    if asynchronous {
                        run_async_conn_op(
                            ctx,
                            id,
                            vaeljs_std::ssh::QueuedOp::SftpTransfer,
                            work,
                            memory_output_to_js,
                        )
                    } else {
                        memory_output_to_js(ctx, run_sync_conn_op(ctx, id, work)?)
                    }
                };
                if asynchronous {
                    catch_to_rejected_promise(&ctx, run)
                } else {
                    run(&ctx)
                }
            },
        )?;
    }
    define_sftp_method(ctx, &sftp, "stat", 1, move |ctx: Ctx<'js>, args| {
        sftp_stat_async(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "statSync", 1, move |ctx: Ctx<'js>, args| {
        sftp_stat(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "readDir", 1, move |ctx: Ctx<'js>, args| {
        sftp_read_dir_async(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "readDirSync", 1, move |ctx: Ctx<'js>, args| {
        sftp_read_dir(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "mkdir", 1, move |ctx: Ctx<'js>, args| {
        sftp_mkdir_async(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "mkdirSync", 1, move |ctx: Ctx<'js>, args| {
        sftp_mkdir(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "remove", 1, move |ctx: Ctx<'js>, args| {
        sftp_remove_async(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "removeSync", 1, move |ctx: Ctx<'js>, args| {
        sftp_remove(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "rmdir", 1, move |ctx: Ctx<'js>, args| {
        sftp_rmdir_async(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "rmdirSync", 1, move |ctx: Ctx<'js>, args| {
        sftp_rmdir(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "upload", 2, move |ctx: Ctx<'js>, args| {
        sftp_upload_async(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "uploadSync", 2, move |ctx: Ctx<'js>, args| {
        sftp_upload(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "download", 2, move |ctx: Ctx<'js>, args| {
        sftp_download_async(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "downloadSync", 2, move |ctx: Ctx<'js>, args| {
        sftp_download(&ctx, id, args)
    })?;
    freeze_native(ctx, &sftp)?;
    Ok(sftp)
}

fn build_connection_object<'js>(ctx: &Ctx<'js>, id: u32) -> Result<Object<'js>> {
    let mut slot_guard = SshSlotGuard { ctx, id: Some(id) };
    let proto = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .ssh_conn_proto
            .borrow()
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    let conn = Class::instance_proto(SshConnectionBrand { id }, proto)?;
    freeze_native(ctx, &conn)?;
    register_gc(ctx, &conn, id)?;
    slot_guard.id = None;
    Ok((*conn).clone())
}

fn acquire_op_from_ctx(ctx: &Ctx<'_>, id: u32) -> Result<(Arc<SshConnInner>, InFlightGuard)> {
    let res = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut ssh_state = state.ssh_state.borrow_mut();
        ssh_state.acquire_op(id)
    };
    match res {
        Ok(pair) => Ok(pair),
        Err((err, closed)) => {
            if closed {
                unregister_gc(ctx, id);
            }
            Err(throw_ssh_error(ctx, err))
        }
    }
}

fn run_sync_conn_op<R>(
    ctx: &Ctx<'_>,
    id: u32,
    op: impl FnOnce(&mut Connection) -> std::result::Result<R, SshError>,
) -> Result<R> {
    let (inner, guard) = acquire_op_from_ctx(ctx, id)?;
    let res = run_on_connection(&inner, &guard, None, op);
    match res {
        Ok(val) => {
            if inner.closed.load(Ordering::Acquire) {
                let _ = close_and_unregister_ssh(ctx, id);
            }
            Ok(val)
        }
        Err((err, closed)) => {
            if closed {
                let _ = close_and_unregister_ssh(ctx, id);
            }
            Err(throw_ssh_error(ctx, err))
        }
    }
}

fn run_async_conn_op<'js, R, F, M>(
    ctx: &Ctx<'js>,
    id: u32,
    kind: vaeljs_std::ssh::QueuedOp,
    work: F,
    map_ok: M,
) -> Result<Value<'js>>
where
    R: Send + 'static,
    F: FnOnce(&mut Connection) -> std::result::Result<R, SshError> + Send + 'static,
    M: for<'a> FnOnce(&Ctx<'a>, R) -> Result<Value<'a>> + Send + 'static,
{
    let (inner, guard) = acquire_op_from_ctx(ctx, id)?;

    #[cfg(target_arch = "wasm32")]
    {
        let _ = (work, map_ok, guard, inner);
        return Err(throw_ssh_error(ctx, SshError::internal()));
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let cancel_inner = Arc::clone(&inner);
        let cancel = CancelHandle::Custom(Box::new(move || cancel_inner.close_abortive()));
        let mut reactor = state.reactor.borrow_mut();
        let completions = reactor.completions_handle();
        let (op_id, promise) = reactor.create_promise(ctx, false, Some(cancel))?;
        drop(reactor);

        let worker_inner = Arc::clone(&inner);
        let enqueued = std::time::Instant::now();
        let deadline = {
            let guard = inner.conn.lock().unwrap_or_else(|err| err.into_inner());
            guard
                .as_ref()
                .map(|conn| conn.deadline_from(enqueued, kind))
                .unwrap_or(enqueued)
        };
        let deadline_inner = Arc::clone(&inner);
        let settle_if_queued = matches!(
            kind,
            vaeljs_std::ssh::QueuedOp::Exec
                | vaeljs_std::ssh::QueuedOp::SftpMetadata
                | vaeljs_std::ssh::QueuedOp::SftpTransfer
        );
        // `started` flips when the worker dequeues the job. `settle_slot` is
        // taken by whichever side settles the JS promise first. `finished` is
        // claimed by whichever side completes first: the worker, or the
        // watchdog. A watchdog that loses must not close a healthy connection.
        let started = Arc::new(AtomicBool::new(false));
        let settle_slot = Arc::new(Mutex::new(Some(())));
        let finished = Arc::new(AtomicBool::new(false));
        let deadline_started = Arc::clone(&started);
        let deadline_slot = Arc::clone(&settle_slot);
        let deadline_finished = Arc::clone(&finished);
        let deadline_completions = Arc::clone(&completions);
        let timed_out = Arc::new(AtomicBool::new(false));
        let deadline_timed_out = Arc::clone(&timed_out);
        let deadline_id = Arc::new(std::sync::Mutex::new(
            completions.register_deadline_callback(
                deadline,
                Box::new(move || {
                    if deadline_finished.swap(true, Ordering::AcqRel) {
                        return;
                    }
                    deadline_timed_out.store(true, Ordering::Release);
                    deadline_inner.close_abortive();
                    if !settle_if_queued || deadline_started.load(Ordering::Acquire) {
                        return;
                    }
                    let taken = deadline_slot
                        .lock()
                        .unwrap_or_else(|err| err.into_inner())
                        .take();
                    if taken.is_none() {
                        return;
                    }
                    deadline_completions.push_resolve(
                        op_id,
                        Box::new(|ctx| {
                            Ok(JsOutcome::Reject(make_ssh_error(ctx, SshError::Timeout)?))
                        }),
                    );
                }),
            ),
        ));
        let worker_deadline = Arc::clone(&deadline_id);
        let worker_completions = Arc::clone(&completions);
        let worker_started = Arc::clone(&started);
        let worker_slot = Arc::clone(&settle_slot);
        let worker_timed_out = Arc::clone(&timed_out);
        let worker_finished = Arc::clone(&finished);
        let dispatch_res = state.ssh_state.borrow_mut().spawn_worker(Box::new(move || {
            // Keep the outer deadline armed for the whole operation. Cancelling
            // it when the worker starts let a stalled transfer run past the
            // enqueue budget. Claim `finished` before releasing the in-flight
            // guard and before cancelling, so a late watchdog cannot close a
            // healthy reused connection.
            let cancel_watchdog = || {
                if let Some(id) = worker_deadline
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .take()
                {
                    worker_completions.cancel_deadline_callback(id);
                }
            };
            worker_started.store(true, Ordering::Release);
            if worker_slot
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .take()
                .is_none()
            {
                // The queued-timeout watchdog already rejected the promise.
                let _already_timed_out = worker_finished.swap(true, Ordering::AcqRel);
                drop(guard);
                cancel_watchdog();
                return;
            }
            let result = run_on_connection(
                &worker_inner,
                &guard,
                Some(&worker_timed_out),
                move |conn| {
                    conn.note_enqueued(enqueued);
                    conn.set_operation_deadline(deadline);
                    work(conn)
                },
            );
            let already_timed_out = worker_finished.swap(true, Ordering::AcqRel);
            drop(guard);
            let timed_out = already_timed_out || worker_timed_out.load(Ordering::Acquire);
            if !already_timed_out {
                cancel_watchdog();
            }
            if timed_out {
                // The watchdog won the finish race and already closed the
                // socket. Settle once here; the callback does not settle a
                // started operation, and a queued callback that already took
                // the slot returned above.
                worker_completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| {
                        let _ = close_and_unregister_ssh(ctx, id);
                        Ok(JsOutcome::Reject(make_ssh_error(ctx, SshError::Timeout)?))
                    }),
                );
                return;
            }
            worker_completions.push_resolve(
                op_id,
                Box::new(move |ctx| match result {
                    Ok(val) => {
                        if worker_inner.closed.load(Ordering::Acquire) {
                            let _ = close_and_unregister_ssh(ctx, id);
                        }
                        match map_ok(ctx, val) {
                            Ok(js_val) => Ok(JsOutcome::Resolve(js_val)),
                            Err(rquickjs::Error::Exception) if ctx.has_exception() => {
                                Ok(JsOutcome::Reject(ctx.catch()))
                            }
                            Err(err) => Err(err),
                        }
                    }
                    Err((err, closed)) => {
                        if closed {
                            let _ = close_and_unregister_ssh(ctx, id);
                        }
                        Ok(JsOutcome::Reject(make_ssh_error(ctx, err)?))
                    }
                }),
            );
        }));
        if let Err(err) = dispatch_res {
            // The job never started. Do not fire the abortive socket shutdown.
            if let Some(id) = deadline_id
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .take()
            {
                completions.cancel_deadline_callback(id);
            }
            let _ = state.reactor.borrow_mut().take_pending_promise(op_id);
            return Err(throw_ssh_error(ctx, err));
        }
        Ok(promise.into_value())
    }
}

fn ensure_connection_open(ctx: &Ctx<'_>, id: u32) -> Result<()> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    if !state.ssh_state.borrow().is_open(id) {
        drop(state);
        unregister_gc(ctx, id);
        return Err(throw_ssh_error(ctx, SshError::Closed));
    }
    Ok(())
}

fn opt_u32_to_js<'js>(ctx: &Ctx<'js>, value: Option<u32>) -> Value<'js> {
    match value {
        Some(v) => Value::new_number(ctx.clone(), f64::from(v)),
        None => Value::new_null(ctx.clone()),
    }
}

const MAX_SAFE_INTEGER_U64: u64 = 9_007_199_254_740_991;

fn sftp_stat_to_js<'js>(ctx: &Ctx<'js>, stat: SftpStat) -> Result<Object<'js>> {
    if stat.size > MAX_SAFE_INTEGER_U64 {
        return Err(limit_error(ctx));
    }
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "size", stat.size as f64)?;
    define_prop(&obj, "isFile", stat.is_file)?;
    define_prop(&obj, "isDir", stat.is_dir)?;
    define_prop(&obj, "isSymlink", stat.is_symlink)?;
    define_prop(&obj, "permissions", opt_u32_to_js(ctx, stat.permissions))?;
    define_prop(&obj, "uid", opt_u32_to_js(ctx, stat.uid))?;
    define_prop(&obj, "gid", opt_u32_to_js(ctx, stat.gid))?;
    define_prop(&obj, "atime", opt_u32_to_js(ctx, stat.atime))?;
    define_prop(&obj, "mtime", opt_u32_to_js(ctx, stat.mtime))?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

fn sftp_dir_entries_to_js<'js>(ctx: &Ctx<'js>, entries: Vec<SftpDirEntry>) -> Result<Array<'js>> {
    if entries.len() > MAX_SFTP_DIR_ENTRIES {
        return Err(limit_error(ctx));
    }
    let array = Array::new(ctx.clone())?;
    for (idx, entry) in entries.into_iter().enumerate() {
        let item = Object::new(ctx.clone())?;
        set_null_proto(ctx, &item)?;
        define_prop(&item, "name", entry.name.as_str())?;
        define_prop(&item, "longName", entry.long_name.as_str())?;
        let stat = sftp_stat_to_js(ctx, entry.stat)?;
        define_prop(&item, "stat", stat)?;
        freeze_native(ctx, &item)?;
        array.as_object().prop(
            idx as u32,
            Property::from(item).writable().enumerable().configurable(),
        )?;
    }
    freeze_native(ctx, array.as_object())?;
    Ok(array)
}

fn sftp_transfer_result_to_js<'js>(
    ctx: &Ctx<'js>,
    result: SftpTransferResult,
) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "bytesTransferred", result.bytes_transferred as f64)?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

fn parse_single_remote_path<'js>(
    ctx: &Ctx<'js>,
    id: u32,
    args: &Rest<Value<'js>>,
    arity_msg: &str,
) -> Result<String> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(ctx, arity_msg));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    ensure_connection_open(ctx, id)?;
    copy_remote_path(ctx, &args.0[0])
}

fn parse_read_dir_args<'js>(
    ctx: &Ctx<'js>,
    id: u32,
    args: &Rest<Value<'js>>,
    arity_msg: &str,
    opts_msg: &str,
) -> Result<(String, Option<usize>)> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(ctx, arity_msg));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    let mut max_entries_val: Option<Value<'js>> = None;
    parse_options(ctx, args.0.get(1), opts_msg, |ctx, key, val| {
        match key {
            "maxEntries" => max_entries_val = Some(val.clone()),
            _ => {
                return Err(Exception::throw_type(
                    ctx,
                    &format!("unknown SFTP readDir option `{key}`"),
                ));
            }
        }
        Ok(())
    })?;
    let max_entries = match max_entries_val {
        Some(ref val) if !val.is_undefined() => Some(optional_int_range(
            ctx,
            Some(val),
            MAX_SFTP_DIR_ENTRIES as u64,
            1,
            MAX_SFTP_DIR_ENTRIES as u64,
            "maxEntries",
        )? as usize),
        _ => None,
    };
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    Ok((remote_path, max_entries))
}

fn parse_mkdir_args<'js>(
    ctx: &Ctx<'js>,
    id: u32,
    args: &Rest<Value<'js>>,
    arity_msg: &str,
    opts_msg: &str,
) -> Result<(String, Option<u32>)> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(ctx, arity_msg));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    let mut mode_val: Option<Value<'js>> = None;
    parse_options(ctx, args.0.get(1), opts_msg, |ctx, key, val| {
        match key {
            "mode" => mode_val = Some(val.clone()),
            _ => {
                return Err(Exception::throw_type(
                    ctx,
                    &format!("unknown SFTP mkdir option `{key}`"),
                ));
            }
        }
        Ok(())
    })?;
    let mode = optional_mode(ctx, mode_val.as_ref())?;
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    Ok((remote_path, mode))
}

fn parse_upload_args<'js>(
    ctx: &Ctx<'js>,
    id: u32,
    args: &Rest<Value<'js>>,
    arity_msg: &str,
    opts_msg: &str,
) -> Result<(String, String, SftpTransferOptions)> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(ctx, arity_msg));
    }
    require_string_arg(ctx, &args.0[0], "localPath must be a string")?;
    require_string_arg(ctx, &args.0[1], "remotePath must be a string")?;
    let mut max_bytes_val: Option<Value<'js>> = None;
    let mut overwrite_val: Option<Value<'js>> = None;
    let mut mode_val: Option<Value<'js>> = None;
    let mut follow_symlinks_val: Option<Value<'js>> = None;
    parse_options(ctx, args.0.get(2), opts_msg, |ctx, key, val| {
        match key {
            "maxBytes" => max_bytes_val = Some(val.clone()),
            "overwrite" => overwrite_val = Some(val.clone()),
            "mode" => mode_val = Some(val.clone()),
            "followSymlinks" => follow_symlinks_val = Some(val.clone()),
            _ => {
                return Err(Exception::throw_type(
                    ctx,
                    &format!("unknown SFTP upload option `{key}`"),
                ));
            }
        }
        Ok(())
    })?;
    let transfer_opts = SftpTransferOptions {
        max_bytes: optional_int_range(
            ctx,
            max_bytes_val.as_ref(),
            DEFAULT_SFTP_MAX_BYTES,
            1,
            HARD_MAX_SFTP_BYTES,
            "maxBytes",
        )?,
        overwrite: optional_bool(
            ctx,
            overwrite_val.as_ref(),
            true,
            "overwrite must be a boolean",
        )?,
        mode: optional_mode(ctx, mode_val.as_ref())?,
        follow_symlinks: optional_bool(
            ctx,
            follow_symlinks_val.as_ref(),
            false,
            "followSymlinks must be a boolean",
        )?,
    };
    ensure_connection_open(ctx, id)?;
    let local_path = copy_local_path(ctx, &args.0[0])?;
    let remote_path = copy_remote_path(ctx, &args.0[1])?;
    Ok((local_path, remote_path, transfer_opts))
}

fn parse_download_args<'js>(
    ctx: &Ctx<'js>,
    id: u32,
    args: &Rest<Value<'js>>,
    arity_msg: &str,
    opts_msg: &str,
) -> Result<(String, String, SftpTransferOptions)> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(ctx, arity_msg));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    require_string_arg(ctx, &args.0[1], "localPath must be a string")?;
    let mut max_bytes_val: Option<Value<'js>> = None;
    let mut overwrite_val: Option<Value<'js>> = None;
    let mut mode_val: Option<Value<'js>> = None;
    let mut follow_symlinks_val: Option<Value<'js>> = None;
    parse_options(ctx, args.0.get(2), opts_msg, |ctx, key, val| {
        match key {
            "maxBytes" => max_bytes_val = Some(val.clone()),
            "overwrite" => overwrite_val = Some(val.clone()),
            "mode" => mode_val = Some(val.clone()),
            "followSymlinks" => follow_symlinks_val = Some(val.clone()),
            _ => {
                return Err(Exception::throw_type(
                    ctx,
                    &format!("unknown SFTP download option `{key}`"),
                ));
            }
        }
        Ok(())
    })?;
    let mode = optional_mode(ctx, mode_val.as_ref())?;
    #[cfg(not(unix))]
    if mode.is_some() {
        return Err(throw_ssh_error(
            ctx,
            SshError::argument("mode is not applied to downloads on this platform"),
        ));
    }
    let transfer_opts = SftpTransferOptions {
        max_bytes: optional_int_range(
            ctx,
            max_bytes_val.as_ref(),
            DEFAULT_SFTP_MAX_BYTES,
            1,
            HARD_MAX_SFTP_BYTES,
            "maxBytes",
        )?,
        overwrite: optional_bool(
            ctx,
            overwrite_val.as_ref(),
            true,
            "overwrite must be a boolean",
        )?,
        mode,
        follow_symlinks: optional_bool(
            ctx,
            follow_symlinks_val.as_ref(),
            false,
            "followSymlinks must be a boolean",
        )?,
    };
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    let local_path = copy_local_path(ctx, &args.0[1])?;
    Ok((remote_path, local_path, transfer_opts))
}

enum MemoryOutput {
    Bytes(Vec<u8>),
    Text(String),
    Unit,
}

fn memory_output_to_js<'js>(ctx: &Ctx<'js>, output: MemoryOutput) -> Result<Value<'js>> {
    use rquickjs::IntoJs as _;
    match output {
        MemoryOutput::Bytes(bytes) => Ok(TypedArray::<u8>::new(ctx.clone(), bytes)?.into_value()),
        MemoryOutput::Text(text) => text.into_js(ctx),
        MemoryOutput::Unit => Ok(Value::new_undefined(ctx.clone())),
    }
}

fn parse_memory_transfer<'js>(
    ctx: &Ctx<'js>,
    args: &Rest<Value<'js>>,
    write: bool,
    text: bool,
) -> Result<
    impl FnOnce(&mut Connection) -> std::result::Result<MemoryOutput, SshError> + Send + 'static + use<>,
> {
    use vaeljs_std::ssh::{MAX_TRANSFER_BYTES, SftpWriteOptions};
    let required = 1 + usize::from(write);
    if !(required..=required + 1).contains(&args.0.len()) {
        return Err(Exception::throw_type(ctx, "invalid SFTP argument count"));
    }
    let path = copy_remote_path(ctx, &args.0[0])?;
    let mut options = SftpWriteOptions::default();
    let mut follow_symlinks = false;
    parse_options(
        ctx,
        args.0.get(required),
        "SFTP options must be an object",
        |ctx, key, value| {
            match key {
                "maxBytes" => {
                    options.max_bytes = optional_int_range(
                        ctx,
                        Some(value),
                        MAX_TRANSFER_BYTES,
                        1,
                        MAX_TRANSFER_BYTES,
                        "maxBytes",
                    )?
                }
                "overwrite" if write => {
                    options.overwrite =
                        optional_bool(ctx, Some(value), true, "overwrite must be a boolean")?
                }
                "mode" if write => options.mode = optional_mode(ctx, Some(value))?,
                "followSymlinks" if !write => {
                    follow_symlinks =
                        optional_bool(ctx, Some(value), false, "followSymlinks must be a boolean")?
                }
                _ => return Err(Exception::throw_type(ctx, "unknown SFTP file option")),
            }
            Ok(())
        },
    )?;
    let bytes = if write {
        let value = &args.0[1];
        let max = options.max_bytes as usize;
        Some(if text {
            copy_string(ctx, value, "text must be a string", max)?.into_bytes()
        } else {
            copy_bytes(ctx, value, "data must be a Uint8Array", max)?
        })
    } else {
        None
    };
    Ok(move |conn: &mut Connection| match bytes {
        Some(bytes) => conn
            .sftp_write_file(&path, &bytes, &options)
            .map(|()| MemoryOutput::Unit),
        None if text => conn
            .sftp_read_text_file(&path, options.max_bytes, follow_symlinks)
            .map(MemoryOutput::Text),
        None => conn
            .sftp_read_file(&path, options.max_bytes, follow_symlinks)
            .map(MemoryOutput::Bytes),
    })
}

fn sftp_stat_async<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        let remote_path =
            parse_single_remote_path(ctx, id, &args, "sftp.stat takes exactly one argument")?;
        run_async_conn_op(
            ctx,
            id,
            vaeljs_std::ssh::QueuedOp::SftpMetadata,
            move |conn| conn.sftp_stat(&remote_path),
            |ctx, stat| Ok(sftp_stat_to_js(ctx, stat)?.into_value()),
        )
    })
}

fn sftp_stat<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let remote_path =
        parse_single_remote_path(ctx, id, &args, "sftp.statSync takes exactly one argument")?;
    let stat = run_sync_conn_op(ctx, id, |conn| conn.sftp_stat(&remote_path))?;
    sftp_stat_to_js(ctx, stat)
}

fn sftp_read_dir_async<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        let (remote_path, max_entries) = parse_read_dir_args(
            ctx,
            id,
            &args,
            "sftp.readDir takes one or two arguments",
            "sftp.readDir options must be a plain object",
        )?;
        run_async_conn_op(
            ctx,
            id,
            vaeljs_std::ssh::QueuedOp::SftpMetadata,
            move |conn| conn.sftp_read_dir(&remote_path, max_entries),
            |ctx, entries| Ok(sftp_dir_entries_to_js(ctx, entries)?.into_value()),
        )
    })
}

fn sftp_read_dir<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    let (remote_path, max_entries) = parse_read_dir_args(
        ctx,
        id,
        &args,
        "sftp.readDirSync takes one or two arguments",
        "sftp.readDirSync options must be a plain object",
    )?;
    let entries = run_sync_conn_op(ctx, id, |conn| {
        conn.sftp_read_dir(&remote_path, max_entries)
    })?;
    sftp_dir_entries_to_js(ctx, entries)
}

fn sftp_mkdir_async<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        let (remote_path, mode) = parse_mkdir_args(
            ctx,
            id,
            &args,
            "sftp.mkdir takes one or two arguments",
            "sftp.mkdir options must be a plain object",
        )?;
        run_async_conn_op(
            ctx,
            id,
            vaeljs_std::ssh::QueuedOp::SftpMetadata,
            move |conn| conn.sftp_mkdir(&remote_path, mode),
            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
        )
    })
}

fn sftp_mkdir<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<()> {
    let (remote_path, mode) = parse_mkdir_args(
        ctx,
        id,
        &args,
        "sftp.mkdirSync takes one or two arguments",
        "sftp.mkdirSync options must be a plain object",
    )?;
    run_sync_conn_op(ctx, id, |conn| conn.sftp_mkdir(&remote_path, mode))
}

fn sftp_remove_async<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        let remote_path =
            parse_single_remote_path(ctx, id, &args, "sftp.remove takes exactly one argument")?;
        run_async_conn_op(
            ctx,
            id,
            vaeljs_std::ssh::QueuedOp::SftpMetadata,
            move |conn| conn.sftp_remove(&remote_path),
            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
        )
    })
}

fn sftp_remove<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<()> {
    let remote_path =
        parse_single_remote_path(ctx, id, &args, "sftp.removeSync takes exactly one argument")?;
    run_sync_conn_op(ctx, id, |conn| conn.sftp_remove(&remote_path))
}

fn sftp_rmdir_async<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        let remote_path =
            parse_single_remote_path(ctx, id, &args, "sftp.rmdir takes exactly one argument")?;
        run_async_conn_op(
            ctx,
            id,
            vaeljs_std::ssh::QueuedOp::SftpMetadata,
            move |conn| conn.sftp_rmdir(&remote_path),
            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
        )
    })
}

fn sftp_rmdir<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<()> {
    let remote_path =
        parse_single_remote_path(ctx, id, &args, "sftp.rmdirSync takes exactly one argument")?;
    run_sync_conn_op(ctx, id, |conn| conn.sftp_rmdir(&remote_path))
}

fn sftp_upload_async<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        let (local_path, remote_path, transfer_opts) = parse_upload_args(
            ctx,
            id,
            &args,
            "sftp.upload takes two or three arguments",
            "sftp.upload options must be a plain object",
        )?;
        run_async_conn_op(
            ctx,
            id,
            vaeljs_std::ssh::QueuedOp::SftpTransfer,
            move |conn| conn.sftp_upload(Path::new(&local_path), &remote_path, &transfer_opts),
            |ctx, res| Ok(sftp_transfer_result_to_js(ctx, res)?.into_value()),
        )
    })
}

fn sftp_upload<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let (local_path, remote_path, transfer_opts) = parse_upload_args(
        ctx,
        id,
        &args,
        "sftp.uploadSync takes two or three arguments",
        "sftp.uploadSync options must be a plain object",
    )?;
    let result = run_sync_conn_op(ctx, id, |conn| {
        conn.sftp_upload(Path::new(&local_path), &remote_path, &transfer_opts)
    })?;
    sftp_transfer_result_to_js(ctx, result)
}

fn sftp_download_async<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        let (remote_path, local_path, transfer_opts) = parse_download_args(
            ctx,
            id,
            &args,
            "sftp.download takes two or three arguments",
            "sftp.download options must be a plain object",
        )?;
        run_async_conn_op(
            ctx,
            id,
            vaeljs_std::ssh::QueuedOp::SftpTransfer,
            move |conn| conn.sftp_download(&remote_path, Path::new(&local_path), &transfer_opts),
            |ctx, res| Ok(sftp_transfer_result_to_js(ctx, res)?.into_value()),
        )
    })
}

fn sftp_download<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let (remote_path, local_path, transfer_opts) = parse_download_args(
        ctx,
        id,
        &args,
        "sftp.downloadSync takes two or three arguments",
        "sftp.downloadSync options must be a plain object",
    )?;
    let result = run_sync_conn_op(ctx, id, |conn| {
        conn.sftp_download(&remote_path, Path::new(&local_path), &transfer_opts)
    })?;
    sftp_transfer_result_to_js(ctx, result)
}

fn read_command<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Vec<u8>> {
    if value.is_string() {
        return Ok(copy_string(
            ctx,
            value,
            "command must be a string or Uint8Array",
            MAX_COMMAND_BYTES,
        )?
        .into_bytes());
    }
    copy_bytes(
        ctx,
        value,
        "command must be a string or Uint8Array",
        MAX_COMMAND_BYTES,
    )
}

fn exec_output_to_js<'js>(ctx: &Ctx<'js>, id: u32, output: ExecOutput) -> Result<Object<'js>> {
    let stdout_owned = output.stdout.clone();
    let stderr_owned = output.stderr.clone();
    let (stdout, stderr) = match TypedArray::<u8>::new(ctx.clone(), output.stdout)
        .and_then(|stdout| Ok((stdout, TypedArray::<u8>::new(ctx.clone(), output.stderr)?)))
    {
        Ok(arrays) => arrays,
        Err(err) => {
            let _ = close_and_unregister_ssh(ctx, id);
            return Err(err);
        }
    };
    let result = Object::new(ctx.clone())?;
    crate::native::set_null_proto(ctx, &result)?;
    result.prop(
        "stdout",
        Property::from(stdout)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    result.prop(
        "stderr",
        Property::from(stderr)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    result.prop(
        "status",
        Property::from(f64::from(output.status))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    let signal = match output.signal {
        Some(signal) => rquickjs::String::from_str(ctx.clone(), &signal)?.into_value(),
        None => Value::new_null(ctx.clone()),
    };
    result.prop(
        "signal",
        Property::from(signal)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    let stdout_text = String::from_utf8_lossy(&stdout_owned).into_owned();
    let stderr_text = String::from_utf8_lossy(&stderr_owned).into_owned();
    let text_fn = Function::new(ctx.clone(), move |_ctx: Ctx<'js>| -> Result<String> {
        Ok(stdout_text.clone())
    })?
    .with_name("text")?
    .with_length(0)?;
    let stderr_text_fn = Function::new(ctx.clone(), move |_ctx: Ctx<'js>| -> Result<String> {
        Ok(stderr_text.clone())
    })?
    .with_name("stderrText")?
    .with_length(0)?;
    result.prop(
        "text",
        Property::from(text_fn)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    result.prop(
        "stderrText",
        Property::from(stderr_text_fn)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    freeze_native(ctx, &result)?;
    Ok(result)
}

fn exec_connection_async<'js>(
    ctx: &Ctx<'js>,
    id: u32,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        if args.0.len() != 1 {
            return Err(Exception::throw_type(
                ctx,
                "exec takes exactly one argument",
            ));
        }
        ensure_connection_open(ctx, id)?;
        let command = read_command(ctx, &args.0[0])?;
        run_async_conn_op(
            ctx,
            id,
            vaeljs_std::ssh::QueuedOp::Exec,
            move |conn| conn.exec(&command),
            move |ctx, output| Ok(exec_output_to_js(ctx, id, output)?.into_value()),
        )
    })
}

fn exec_connection<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            ctx,
            "execSync takes exactly one argument",
        ));
    }
    ensure_connection_open(ctx, id)?;
    let command = read_command(ctx, &args.0[0])?;
    let output = run_sync_conn_op(ctx, id, |conn| conn.exec(&command))?;
    exec_output_to_js(ctx, id, output)
}

fn close_connection_async<'js>(
    ctx: &Ctx<'js>,
    id: u32,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(ctx, |ctx| {
        if !args.0.is_empty() {
            return Err(Exception::throw_type(ctx, "close takes no arguments"));
        }
        close_and_unregister_ssh(ctx, id)?;
        resolved_promise(ctx, Value::new_undefined(ctx.clone()))
    })
}

fn close_connection<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<()> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(ctx, "closeSync takes no arguments"));
    }
    close_and_unregister_ssh(ctx, id)
}

fn is_connection_closed(ctx: &Ctx<'_>, id: u32) -> Result<bool> {
    let is_open = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state.ssh_state.borrow().is_open(id)
    };
    if !is_open {
        unregister_gc(ctx, id);
    }
    Ok(!is_open)
}

/// The native QuickJS module served for `vael:ssh`.
pub(super) struct SshModule;

impl ModuleDef for SshModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::ssh::EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(
            ctx,
            exports,
            vaeljs_std::ssh::SPECIFIER,
            vaeljs_std::ssh::EXPORTS,
            false,
        )
    }
}
