//! In-memory SQLite pool for `:memory:` databases.
//!
//! `neotales-dbapi-sqlite` quarantines and closes any physical connection whose
//! dispatched statement returns an error. For `:memory:`, where a single
//! physical connection owns the entire ephemeral database, that destroys all
//! tables and rows on any constraint or syntax error.
//!
//! [`InMemorySqlitePool`] owns one dedicated worker thread holding a single
//! `rusqlite::Connection::open_in_memory()` and keeps it alive across statement
//! errors while preserving `neotales-dbapi` validation, `RowLimit`,
//! `ConstraintKind`, cooperative cancellation, and `SqlitePool` migration
//! support. Dropping/closing the pool exits the worker and frees the database.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::Duration;

use neotales_dbapi::query::{Ident, savepoint_statements};
use neotales_dbapi::{
    BufferedReader, Capabilities, ConstraintKind, DbError, DbFuture, DbType, Dialect, ErrorKind,
    ExecuteOptions, ImmediateTransaction, Parameter, Pool, PoolDefaults, QueryOptions, Reader, Row,
    RowLimit, Session, SqlitePool, Transaction, TxOptions, Value, wire,
};
use rusqlite::fallible_iterator::FallibleIterator as _;
use rusqlite::types::ValueRef;
use rusqlite::{
    Batch, Connection, Error as SqliteError, InterruptHandle, Statement, ffi::ErrorCode,
};

use crate::config::SqlitePragmas;

// ---------------------------------------------------------------------------
// Pure-std async synchronization (vaeljs-dbapi has no tokio dependency under
// default `sqlite`-only features).
// ---------------------------------------------------------------------------

struct AsyncLockState {
    locked: bool,
    waiters: VecDeque<(u64, Waker)>,
    next_waiter_id: u64,
}

struct AsyncLock {
    state: Mutex<AsyncLockState>,
}

impl AsyncLock {
    fn new() -> Self {
        Self {
            state: Mutex::new(AsyncLockState {
                locked: false,
                waiters: VecDeque::new(),
                next_waiter_id: 1,
            }),
        }
    }

    fn lock(self: &Arc<Self>) -> LockFuture {
        LockFuture {
            lock: Arc::clone(self),
            waiter_id: None,
            acquired: false,
        }
    }

    fn unlock(&self) {
        let waiters = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.locked = false;
            std::mem::take(&mut state.waiters)
        };
        for (_id, waker) in waiters {
            waker.wake();
        }
    }
}

struct LockFuture {
    lock: Arc<AsyncLock>,
    waiter_id: Option<u64>,
    acquired: bool,
}

impl Drop for LockFuture {
    fn drop(&mut self) {
        // Remove a cancelled waiter's entry so repeated cancelled
        // acquisitions cannot grow `waiters` without bound.
        if self.acquired {
            return;
        }
        if let Some(id) = self.waiter_id {
            let mut state = self
                .lock
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.waiters.retain(|(wid, _)| *wid != id);
        }
    }
}

impl Future for LockFuture {
    type Output = AsyncLockGuard;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        enum Action {
            Acquire,
            Wait(u64),
        }
        let existing_id = self.waiter_id;
        let action = {
            let mut state = self
                .lock
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !state.locked {
                state.locked = true;
                Action::Acquire
            } else {
                let waker = cx.waker();
                let waiter_id = existing_id.unwrap_or_else(|| {
                    let id = state.next_waiter_id;
                    state.next_waiter_id = state.next_waiter_id.wrapping_add(1).max(1);
                    id
                });
                // Key strictly by `waiter_id`: never deduplicate distinct
                // waiters that happen to share a waker (`will_wake`), or
                // cancelling one waiter would drop the other's wake
                // registration and strand it forever.
                if let Some(entry) = state.waiters.iter_mut().find(|(wid, _)| *wid == waiter_id) {
                    entry.1 = waker.clone();
                } else {
                    state.waiters.push_back((waiter_id, waker.clone()));
                }
                Action::Wait(waiter_id)
            }
        };
        match action {
            Action::Acquire => {
                self.acquired = true;
                Poll::Ready(AsyncLockGuard {
                    lock: Arc::clone(&self.lock),
                })
            }
            Action::Wait(waiter_id) => {
                self.waiter_id = Some(waiter_id);
                Poll::Pending
            }
        }
    }
}

struct AsyncLockGuard {
    lock: Arc<AsyncLock>,
}

impl Drop for AsyncLockGuard {
    fn drop(&mut self) {
        self.lock.unlock();
    }
}

struct OneshotState<T> {
    value: Option<T>,
    waker: Option<Waker>,
    closed: bool,
}

struct OneshotSender<T> {
    state: Arc<Mutex<OneshotState<T>>>,
}

impl<T> OneshotSender<T> {
    fn send(self, value: T) -> bool {
        let waker = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if st.closed {
                return false;
            }
            st.value = Some(value);
            st.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
        true
    }
}

impl<T> Drop for OneshotSender<T> {
    fn drop(&mut self) {
        let waker = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.closed = true;
            st.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

struct OneshotReceiver<T> {
    state: Arc<Mutex<OneshotState<T>>>,
}

impl<T> Future for OneshotReceiver<T> {
    type Output = Result<T, ()>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(val) = st.value.take() {
            return Poll::Ready(Ok(val));
        }
        if st.closed {
            return Poll::Ready(Err(()));
        }
        st.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl<T> Drop for OneshotReceiver<T> {
    fn drop(&mut self) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.closed = true;
        st.waker = None;
    }
}

fn oneshot<T>() -> (OneshotSender<T>, OneshotReceiver<T>) {
    let state = Arc::new(Mutex::new(OneshotState {
        value: None,
        waker: None,
        closed: false,
    }));
    (
        OneshotSender {
            state: Arc::clone(&state),
        },
        OneshotReceiver { state },
    )
}

struct CleanupSignal {
    done: Mutex<(bool, Vec<Waker>)>,
}

impl CleanupSignal {
    fn new() -> Self {
        Self {
            done: Mutex::new((false, Vec::new())),
        }
    }

    fn mark_done(&self) {
        let waiters = {
            let mut st = self
                .done
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.0 = true;
            std::mem::take(&mut st.1)
        };
        for w in waiters {
            w.wake();
        }
    }

    fn wait(&self) -> CleanupFuture<'_> {
        CleanupFuture { signal: self }
    }
}

struct CleanupFuture<'a> {
    signal: &'a CleanupSignal,
}

impl Future for CleanupFuture<'_> {
    type Output = Result<(), DbError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut st = self
            .signal
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.0 {
            return Poll::Ready(Ok(()));
        }
        let waker = cx.waker();
        if !st.1.iter().any(|w| w.will_wake(waker)) {
            st.1.push(waker.clone());
        }
        Poll::Pending
    }
}

// ---------------------------------------------------------------------------
// Worker protocol
// ---------------------------------------------------------------------------

enum Command {
    Execute {
        op_id: u64,
        sql: String,
        parameters: Vec<Value>,
        in_transaction: bool,
        reply: OneshotSender<Result<u64, DbError>>,
    },
    Fetch {
        op_id: u64,
        sql: String,
        parameters: Vec<Value>,
        limit: RowLimit,
        in_transaction: bool,
        reply: OneshotSender<Result<Vec<Row>, DbError>>,
    },
    Script {
        op_id: u64,
        sql: String,
        in_transaction: bool,
        reply: OneshotSender<Result<(), DbError>>,
    },
    SetBusyTimeout {
        op_id: u64,
        timeout: Duration,
        reply: OneshotSender<Result<(), DbError>>,
    },
    Begin {
        op_id: u64,
        immediate: bool,
        reply: OneshotSender<Result<(), DbError>>,
    },
    Commit {
        op_id: u64,
        reply: OneshotSender<Result<(), DbError>>,
    },
    Rollback {
        op_id: u64,
        reply: OneshotSender<Result<(), DbError>>,
    },
    EnsureAutocommit {
        reply: OneshotSender<()>,
    },
}

struct AbortGuard<'a> {
    op_id: u64,
    cancelled_op_id: &'a AtomicU64,
    interrupt: &'a InterruptHandle,
    armed: bool,
}

impl<'a> AbortGuard<'a> {
    fn new(op_id: u64, cancelled_op_id: &'a AtomicU64, interrupt: &'a InterruptHandle) -> Self {
        Self {
            op_id,
            cancelled_op_id,
            interrupt,
            armed: true,
        }
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for AbortGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.cancelled_op_id.store(self.op_id, Ordering::Release);
            self.interrupt.interrupt();
        }
    }
}

/// Poisons the owning transaction if a dispatched future is dropped
/// (cancelled) before its reply arrives: the worker may still apply the
/// write, so a later commit must fail closed.
struct DispatchCancelGuard {
    poison: Option<Arc<AtomicBool>>,
    completed: bool,
}

impl Drop for DispatchCancelGuard {
    fn drop(&mut self) {
        if !self.completed
            && let Some(flag) = &self.poison
        {
            flag.store(true, Ordering::Release);
        }
    }
}

struct PoolInner {
    sender: Option<mpsc::Sender<Command>>,
    closed: bool,
}

enum OpenTarget {
    Memory,
    ReadOnlyFile(std::path::PathBuf),
}

/// Dedicated single-connection SQLite pool for `:memory:` (surviving transient
/// SQL and constraint errors) or strictly read-only file inspection.
pub(crate) struct InMemorySqlitePool {
    busy_timeout: Duration,
    inner: Mutex<PoolInner>,
    gate: Arc<AsyncLock>,
    interrupt: Arc<InterruptHandle>,
    #[allow(dead_code)]
    active_op_id: Arc<AtomicU64>,
    cancelled_op_id: Arc<AtomicU64>,
    next_op_id: AtomicU64,
    worker_panicked: Arc<AtomicBool>,
    cleanup: Arc<CleanupSignal>,
}

impl InMemorySqlitePool {
    #[allow(dead_code)]
    pub(crate) fn open(busy_timeout: Duration) -> Result<Arc<Self>, DbError> {
        Self::open_with_pragmas(busy_timeout, SqlitePragmas::default())
    }

    pub(crate) fn open_with_pragmas(
        busy_timeout: Duration,
        pragmas: SqlitePragmas,
    ) -> Result<Arc<Self>, DbError> {
        Self::open_target(OpenTarget::Memory, busy_timeout, pragmas)
    }

    pub(crate) fn open_readonly_file(
        path: &std::path::Path,
        busy_timeout: Duration,
    ) -> Result<Arc<Self>, DbError> {
        Self::open_target(
            OpenTarget::ReadOnlyFile(path.to_path_buf()),
            busy_timeout,
            SqlitePragmas::default(),
        )
    }

    fn open_target(
        target: OpenTarget,
        busy_timeout: Duration,
        pragmas: SqlitePragmas,
    ) -> Result<Arc<Self>, DbError> {
        let timeout_ms = busy_timeout.as_millis();
        if timeout_ms == 0 || timeout_ms > i32::MAX as u128 {
            return Err(DbError::new(ErrorKind::InvalidArgument));
        }

        let (open_tx, open_rx) = mpsc::channel::<Result<InterruptHandle, DbError>>();
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        let active_op_id = Arc::new(AtomicU64::new(0));
        let cancelled_op_id = Arc::new(AtomicU64::new(0));
        let worker_panicked = Arc::new(AtomicBool::new(false));
        let cleanup = Arc::new(CleanupSignal::new());

        let w_active = Arc::clone(&active_op_id);
        let w_cancelled = Arc::clone(&cancelled_op_id);
        let w_panicked = Arc::clone(&worker_panicked);
        let w_cleanup = Arc::clone(&cleanup);

        thread::Builder::new()
            .name("vaeljs-sqlite-mem".to_owned())
            .spawn(move || {
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    worker_main(
                        target,
                        busy_timeout,
                        pragmas,
                        open_tx,
                        cmd_rx,
                        &w_active,
                        &w_cancelled,
                    );
                }));
                if res.is_err() {
                    w_panicked.store(true, Ordering::Release);
                }
                w_cleanup.mark_done();
            })
            .map_err(|_| DbError::new(ErrorKind::Connection))?;

        let interrupt = open_rx
            .recv()
            .map_err(|_| DbError::new(ErrorKind::Connection))??;

        Ok(Arc::new(Self {
            busy_timeout,
            inner: Mutex::new(PoolInner {
                sender: Some(cmd_tx),
                closed: false,
            }),
            gate: Arc::new(AsyncLock::new()),
            interrupt: Arc::new(interrupt),
            active_op_id,
            cancelled_op_id,
            next_op_id: AtomicU64::new(1),
            worker_panicked,
            cleanup,
        }))
    }

    fn sender(&self) -> Result<mpsc::Sender<Command>, DbError> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.closed {
            return Err(DbError::new(ErrorKind::Connection));
        }
        inner
            .sender
            .clone()
            .ok_or_else(|| DbError::new(ErrorKind::Connection))
    }

    fn next_op(&self) -> u64 {
        self.next_op_id.fetch_add(1, Ordering::Relaxed)
    }

    async fn acquire_session_inner(self: &Arc<Self>) -> Result<InMemorySession, DbError> {
        // Check closed before waiting so closed pools reject promptly.
        let sender = self.sender()?;
        let guard = self.gate.lock().await;
        // Re-check closed after acquiring the gate.
        let _ = self.sender()?;

        // Ensure the physical connection is back in autocommit and has the
        // pool's default busy timeout before handing out the session.
        let (tx, rx) = oneshot();
        if sender
            .send(Command::EnsureAutocommit { reply: tx })
            .is_err()
        {
            return Err(DbError::new(ErrorKind::Connection));
        }
        if rx.await.is_err() {
            return Err(DbError::new(ErrorKind::Connection));
        }

        let op_id = self.next_op();
        let (tx, rx) = oneshot();
        if sender
            .send(Command::SetBusyTimeout {
                op_id,
                timeout: self.busy_timeout,
                reply: tx,
            })
            .is_err()
        {
            return Err(DbError::new(ErrorKind::Connection));
        }
        rx.await
            .map_err(|()| DbError::new(ErrorKind::Connection))??;

        Ok(InMemorySession {
            pool: Arc::clone(self),
            sender,
            _guard: guard,
            in_transaction: false,
            needs_rollback: false,
            tx_poisoned_flag: Arc::new(AtomicBool::new(false)),
            stmt_counter: AtomicU64::new(1),
        })
    }
}

impl Drop for InMemorySqlitePool {
    fn drop(&mut self) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.closed = true;
        inner.sender = None;
    }
}

impl InMemorySqlitePool {
    fn capabilities(&self) -> Capabilities {
        // `Capabilities` is `#[non_exhaustive]` in neotales-dbapi 0.1; use
        // its builders over the defaults (all false).
        Capabilities::default()
            .with_transactions(true)
            .with_trusted_scripts(true)
    }

    fn dialect(&self) -> Option<Dialect> {
        Some(Dialect::Sqlite)
    }

    fn close(&self) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.closed = true;
        inner.sender = None;
    }

    fn wait_for_cleanup_async(&self) -> DbFuture<'_, ()> {
        Box::pin(async move {
            self.cleanup.wait().await?;
            if self.worker_panicked.load(Ordering::Acquire) {
                Err(DbError::new(ErrorKind::Connection))
            } else {
                Ok(())
            }
        })
    }
}

/// Cloneable handle wrapping `Arc<InMemorySqlitePool>` so `Pool::acquire_async`
/// and `SqlitePool::acquire_sqlite_async` can clone the `Arc` into `InMemorySession`.
#[derive(Clone)]
pub(crate) struct InMemoryPoolHandle(pub(crate) Arc<InMemorySqlitePool>);

impl InMemoryPoolHandle {
    #[allow(dead_code)]
    pub(crate) fn open(busy_timeout: Duration) -> Result<Self, DbError> {
        InMemorySqlitePool::open(busy_timeout).map(Self)
    }

    pub(crate) fn open_with_pragmas(
        busy_timeout: Duration,
        pragmas: SqlitePragmas,
    ) -> Result<Self, DbError> {
        InMemorySqlitePool::open_with_pragmas(busy_timeout, pragmas).map(Self)
    }

    pub(crate) fn open_readonly_file(
        path: &std::path::Path,
        busy_timeout: Duration,
    ) -> Result<Self, DbError> {
        InMemorySqlitePool::open_readonly_file(path, busy_timeout).map(Self)
    }
}

impl Pool for InMemoryPoolHandle {
    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }

    fn dialect(&self) -> Option<Dialect> {
        self.0.dialect()
    }

    fn close(&self) {
        self.0.close();
    }

    fn wait_for_cleanup_async(&self) -> DbFuture<'_, ()> {
        self.0.wait_for_cleanup_async()
    }

    fn acquire_async(&self) -> DbFuture<'_, Box<dyn Session>> {
        Box::pin(async move {
            let session = self.0.acquire_session_inner().await?;
            Ok(Box::new(session) as Box<dyn Session>)
        })
    }
}

impl SqlitePool for InMemoryPoolHandle {
    fn busy_timeout(&self) -> Duration {
        self.0.busy_timeout
    }

    fn acquire_sqlite_async(&self) -> DbFuture<'_, Box<dyn ImmediateTransaction>> {
        Box::pin(async move {
            let session = self.0.acquire_session_inner().await?;
            Ok(Box::new(session) as Box<dyn ImmediateTransaction>)
        })
    }
}

// ---------------------------------------------------------------------------
// Session & Transaction
// ---------------------------------------------------------------------------

struct InMemorySession {
    pool: Arc<InMemorySqlitePool>,
    sender: mpsc::Sender<Command>,
    _guard: AsyncLockGuard,
    in_transaction: bool,
    needs_rollback: bool,
    tx_poisoned_flag: Arc<AtomicBool>,
    stmt_counter: AtomicU64,
}

impl Drop for InMemorySession {
    fn drop(&mut self) {
        if self.in_transaction || self.needs_rollback {
            let (tx, _rx) = oneshot();
            let _ = self.sender.send(Command::EnsureAutocommit { reply: tx });
        }
    }
}

impl InMemorySession {
    async fn dispatch<T>(
        &self,
        make_cmd: impl FnOnce(u64, OneshotSender<Result<T, DbError>>) -> Command,
        disconnect: ErrorKind,
        poison_on_cancel: Option<Arc<AtomicBool>>,
    ) -> Result<T, DbError> {
        let op_id = self.pool.next_op();
        let (tx, rx) = oneshot();
        if self.sender.send(make_cmd(op_id, tx)).is_err() {
            return Err(DbError::new(ErrorKind::Connection));
        }
        let mut cancel_guard = DispatchCancelGuard {
            poison: poison_on_cancel,
            completed: false,
        };
        let guard = AbortGuard::new(op_id, &self.pool.cancelled_op_id, &self.pool.interrupt);
        let delivered = rx.await;
        cancel_guard.completed = true;
        guard.disarm();
        match delivered {
            Ok(result) => result,
            Err(()) => Err(DbError::new(disconnect)),
        }
    }

    fn prepare_statement(
        &self,
        options: &QueryOptions,
        sql: &str,
    ) -> Result<(String, Vec<Value>), DbError> {
        let (resolved_sql, resolved_params) = options.resolve_for_dialect(sql, Dialect::Sqlite)?;
        let resolved_sql_str = resolved_sql.as_ref();
        check_sql(resolved_sql_str)?;
        check_one_statement(resolved_sql_str)?;
        check_not_transaction_control(resolved_sql_str)?;
        check_arity(resolved_sql_str, resolved_params.as_ref())?;
        Ok((
            resolved_sql.into_owned(),
            resolved_params
                .iter()
                .map(|parameter| parameter.value().clone())
                .collect(),
        ))
    }

    /// Rolls back any abandoned transaction left by a dropped
    /// `InMemoryTransaction` before the session is reused, so a later
    /// ordinary statement can never execute inside that transaction.
    async fn ensure_no_abandoned_tx(&mut self) -> Result<(), DbError> {
        if !(self.needs_rollback || self.in_transaction) {
            return Ok(());
        }
        let res = self
            .dispatch(
                |op_id, reply| Command::Rollback { op_id, reply },
                ErrorKind::Connection,
                None,
            )
            .await;
        self.in_transaction = false;
        self.needs_rollback = res.is_err();
        res
    }

    fn next_stmt_savepoint_name(&self) -> String {
        let n = self.stmt_counter.fetch_add(1, Ordering::Relaxed);
        format!("__vael_stmt_{n}")
    }

    fn poison_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.tx_poisoned_flag)
    }

    async fn begin_tx<'a>(
        &'a mut self,
        immediate: bool,
    ) -> Result<Box<dyn Transaction<'a> + 'a>, DbError> {
        self.ensure_no_abandoned_tx().await?;
        // Arm rollback BEFORE dispatching BEGIN: if this future is dropped
        // after the worker executes BEGIN but before the reply is awaited,
        // the session still knows an untracked transaction may exist and
        // the next operation rolls it back instead of running inside it.
        // (A failed BEGIN leaves autocommit intact, so that later rollback
        // is a harmless no-op on the worker.)
        self.needs_rollback = true;
        self.dispatch(
            |op_id, reply| Command::Begin {
                op_id,
                immediate,
                reply,
            },
            ErrorKind::Connection,
            None,
        )
        .await?;
        self.tx_poisoned_flag.store(false, Ordering::Release);
        self.in_transaction = true;
        self.needs_rollback = true;
        Ok(Box::new(InMemoryTransaction {
            session: self,
            savepoint_stack: Vec::new(),
            poisoned: false,
            done: false,
        }))
    }
}

impl Session for InMemorySession {
    fn dialect(&self) -> Option<Dialect> {
        Some(Dialect::Sqlite)
    }

    fn execute_async<'a>(
        &'a mut self,
        sql: &'a str,
        mut options: QueryOptions,
    ) -> DbFuture<'a, u64> {
        Box::pin(async move {
            self.ensure_no_abandoned_tx().await?;
            options.prepare_execute_provider(PoolDefaults::default())?;
            check_timeout(options.provider_execute_options())?;
            if let Some(ms) = busy_timeout_assignment_ms(sql) {
                let dur = Duration::from_millis(ms);
                self.dispatch(
                    |op_id, reply| Command::SetBusyTimeout {
                        op_id,
                        timeout: dur,
                        reply,
                    },
                    ErrorKind::WriteOutcomeUnknown,
                    None,
                )
                .await?;
                return Ok(0);
            }
            let (sql, parameters) = self.prepare_statement(&options, sql)?;
            self.dispatch(
                |op_id, reply| Command::Execute {
                    op_id,
                    sql,
                    parameters,
                    in_transaction: false,
                    reply,
                },
                ErrorKind::WriteOutcomeUnknown,
                None,
            )
            .await
        })
    }

    fn fetch_async<'a>(
        &'a mut self,
        sql: &'a str,
        mut options: QueryOptions,
    ) -> DbFuture<'a, Box<dyn Reader + 'a>> {
        Box::pin(async move {
            self.ensure_no_abandoned_tx().await?;
            let limit = options.prepare_provider(PoolDefaults::default())?;
            check_timeout(options.provider_execute_options())?;
            let (sql, parameters) = self.prepare_statement(&options, sql)?;
            let rows = self
                .dispatch(
                    |op_id, reply| Command::Fetch {
                        op_id,
                        sql,
                        parameters,
                        limit,
                        in_transaction: false,
                        reply,
                    },
                    ErrorKind::WriteOutcomeUnknown,
                    None,
                )
                .await?;
            Ok(Box::new(BufferedReader::new(rows)) as Box<dyn Reader + 'a>)
        })
    }

    // neotales-migration-* 0.1 backends preflight trusted scripts before
    // executing them; the trait default is `Unsupported`, so mirror the
    // validation `execute_trusted_script_async` applies.
    fn preflight_trusted_script(&self, sql: &str) -> Result<(), DbError> {
        check_trusted_script(sql)
    }

    fn execute_trusted_script_async<'a>(
        &'a mut self,
        sql: &'a str,
        mut options: QueryOptions,
    ) -> DbFuture<'a, ()> {
        Box::pin(async move {
            self.ensure_no_abandoned_tx().await?;
            options.prepare_script_provider(PoolDefaults::default())?;
            check_timeout(options.provider_execute_options())?;
            check_trusted_script(sql)?;
            let owned = sql.to_owned();
            self.dispatch(
                |op_id, reply| Command::Script {
                    op_id,
                    sql: owned,
                    in_transaction: false,
                    reply,
                },
                ErrorKind::WriteOutcomeUnknown,
                None,
            )
            .await
        })
    }

    fn begin_async<'a>(
        &'a mut self,
        options: TxOptions,
    ) -> DbFuture<'a, Box<dyn Transaction<'a> + 'a>> {
        Box::pin(async move {
            if options.isolation.is_some() || options.read_only == Some(true) {
                return Err(DbError::new(ErrorKind::Unsupported));
            }
            self.begin_tx(false).await
        })
    }
}

impl ImmediateTransaction for InMemorySession {
    fn begin_immediate_async<'a>(&'a mut self) -> DbFuture<'a, Box<dyn Transaction<'a> + 'a>> {
        Box::pin(async move { self.begin_tx(true).await })
    }
}

/// Whether a statement error leaves the physical SQLite transaction unusable.
///
/// Statement-local failures (a constraint violation, busy/locked, row-limit
/// overflow, invalid argument, unsupported, or server error) do not abort a
/// SQLite transaction: the failed statement is rolled back to its implicit
/// per-statement savepoint and earlier statements in the transaction remain
/// committable. This also covers errors that could otherwise leave partial
/// writes (`ON CONFLICT FAIL`, `RETURNING` overflow) because the savepoint
/// rollback discards them. If that rollback/release itself fails, the
/// transaction is poisoned fail-closed. This mirrors the
/// `reject` policy of the published `neotales-dbapi-sqlite` provider
/// (`session.rs`). Every other kind may have lost the connection/worker or
/// left the write outcome unknown, so the transaction is poisoned fail-closed.
fn poisons_transaction(kind: ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::Constraint
            | ErrorKind::Busy
            | ErrorKind::Overflow
            | ErrorKind::InvalidArgument
            | ErrorKind::Unsupported
            | ErrorKind::Server
    )
}

struct InMemoryTransaction<'session> {
    session: &'session mut InMemorySession,
    // Public (caller-opened) savepoints, in opening order, normalized to
    // lowercase (SQLite savepoint names are case-insensitive). This models
    // SQLite's nested-savepoint stack exactly: `RELEASE SAVEPOINT a`
    // removes `a` AND every savepoint opened after it, while
    // `ROLLBACK TO SAVEPOINT a` discards only the inner savepoints and
    // keeps `a` itself active. The implicit per-statement savepoints
    // (`begin_stmt_savepoint` et al.) are transient, are released before
    // the next operation, and are deliberately not tracked here.
    savepoint_stack: Vec<String>,
    poisoned: bool,
    done: bool,
}

/// Pushes a newly opened savepoint onto the stack (normalized).
fn push_savepoint(stack: &mut Vec<String>, name: &str) {
    stack.push(name.to_ascii_lowercase());
}

/// Applies SQLite `RELEASE SAVEPOINT <name>` stack semantics: truncate
/// at the topmost (last) matching `<name>`, removing it and every
/// savepoint opened after it. A missing name is a no-op here (the
/// native `RELEASE` will already have failed in that case).
fn release_savepoint_from_stack(stack: &mut Vec<String>, name: &str) {
    let normalized = name.to_ascii_lowercase();
    if let Some(idx) = stack.iter().rposition(|open| *open == normalized) {
        stack.truncate(idx);
    }
}

/// Applies SQLite `ROLLBACK TO SAVEPOINT <name>` stack semantics:
/// truncate to just past the topmost matching `<name>`, discarding
/// inner savepoints while keeping `<name>` itself active.
fn rollback_to_savepoint_in_stack(stack: &mut Vec<String>, name: &str) {
    let normalized = name.to_ascii_lowercase();
    if let Some(idx) = stack.iter().rposition(|open| *open == normalized) {
        stack.truncate(idx + 1);
    }
}

impl Drop for InMemoryTransaction<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.session.needs_rollback = true;
        }
    }
}

impl<'session> InMemoryTransaction<'session> {
    fn sync_poison(&mut self) {
        if self.session.tx_poisoned_flag.load(Ordering::Acquire) {
            self.poisoned = true;
        }
    }

    fn poisoned_now(&mut self) -> bool {
        self.sync_poison();
        self.poisoned
    }

    /// Whether any public savepoint is still open on this transaction.
    /// COMMIT with savepoints pending is rejected (poisoned) because the
    /// native `COMMIT` would implicitly release them and could commit
    /// work the caller intended to roll back to a savepoint.
    fn savepoints_pending(&self) -> bool {
        !self.savepoint_stack.is_empty()
    }

    /// Opens the implicit per-statement savepoint that makes a failed
    /// statement atomic even inside a transaction: `ON CONFLICT FAIL`
    /// partial writes and `RETURNING` row-limit overflow are rolled back to
    /// this savepoint on error instead of silently committing.
    async fn begin_stmt_savepoint(&mut self) -> Result<String, DbError> {
        let name = self.session.next_stmt_savepoint_name();
        let sql = format!("SAVEPOINT \"{name}\"");
        let res = self
            .session
            .dispatch(
                |op_id, reply| Command::Execute {
                    op_id,
                    sql,
                    parameters: Vec::new(),
                    in_transaction: true,
                    reply,
                },
                ErrorKind::WriteOutcomeUnknown,
                Some(self.session.poison_flag()),
            )
            .await;
        self.sync_poison();
        match res {
            Ok(_) => Ok(name),
            Err(err) => {
                self.poisoned = true;
                Err(err)
            }
        }
    }

    async fn release_stmt_savepoint(&mut self, name: &str) -> Result<(), DbError> {
        let owned = name.to_owned();
        let sql = format!("RELEASE SAVEPOINT \"{owned}\"");
        let res = self
            .session
            .dispatch(
                |op_id, reply| Command::Execute {
                    op_id,
                    sql,
                    parameters: Vec::new(),
                    in_transaction: true,
                    reply,
                },
                ErrorKind::WriteOutcomeUnknown,
                Some(self.session.poison_flag()),
            )
            .await;
        self.sync_poison();
        match res {
            Ok(_) => Ok(()),
            Err(err) => {
                self.poisoned = true;
                Err(err)
            }
        }
    }

    async fn rollback_stmt_savepoint(&mut self, name: &str) -> Result<(), DbError> {
        let owned = name.to_owned();
        let sql = format!("ROLLBACK TO SAVEPOINT \"{owned}\"");
        let res = self
            .session
            .dispatch(
                |op_id, reply| Command::Execute {
                    op_id,
                    sql,
                    parameters: Vec::new(),
                    in_transaction: true,
                    reply,
                },
                ErrorKind::WriteOutcomeUnknown,
                Some(self.session.poison_flag()),
            )
            .await;
        self.sync_poison();
        if let Err(err) = res {
            self.poisoned = true;
            return Err(err);
        }
        let sql = format!("RELEASE SAVEPOINT \"{owned}\"");
        let res = self
            .session
            .dispatch(
                |op_id, reply| Command::Execute {
                    op_id,
                    sql,
                    parameters: Vec::new(),
                    in_transaction: true,
                    reply,
                },
                ErrorKind::WriteOutcomeUnknown,
                Some(self.session.poison_flag()),
            )
            .await;
        self.sync_poison();
        match res {
            Ok(_) => Ok(()),
            Err(err) => {
                self.poisoned = true;
                Err(err)
            }
        }
    }
}

impl<'session> Transaction<'session> for InMemoryTransaction<'session> {
    fn dialect(&self) -> Option<Dialect> {
        Some(Dialect::Sqlite)
    }

    fn execute_async<'a>(
        &'a mut self,
        sql: &'a str,
        mut options: QueryOptions,
    ) -> DbFuture<'a, u64> {
        Box::pin(async move {
            if self.poisoned_now() {
                return Err(DbError::new(ErrorKind::Connection));
            }
            options.prepare_execute_provider(PoolDefaults::default())?;
            check_timeout(options.provider_execute_options())?;
            let (sql, parameters) = self.session.prepare_statement(&options, sql)?;
            let sp = self.begin_stmt_savepoint().await?;
            let res = self
                .session
                .dispatch(
                    |op_id, reply| Command::Execute {
                        op_id,
                        sql,
                        parameters,
                        in_transaction: true,
                        reply,
                    },
                    ErrorKind::WriteOutcomeUnknown,
                    Some(self.session.poison_flag()),
                )
                .await;
            self.sync_poison();
            match res {
                Ok(value) => {
                    self.release_stmt_savepoint(&sp).await?;
                    Ok(value)
                }
                Err(err) => {
                    let _ = self.rollback_stmt_savepoint(&sp).await;
                    if poisons_transaction(err.kind()) {
                        self.poisoned = true;
                    }
                    Err(err)
                }
            }
        })
    }

    fn fetch_async<'a>(
        &'a mut self,
        sql: &'a str,
        mut options: QueryOptions,
    ) -> DbFuture<'a, Box<dyn Reader + 'a>> {
        Box::pin(async move {
            if self.poisoned_now() {
                return Err(DbError::new(ErrorKind::Connection));
            }
            let limit = options.prepare_provider(PoolDefaults::default())?;
            check_timeout(options.provider_execute_options())?;
            let (sql, parameters) = self.session.prepare_statement(&options, sql)?;
            let sp = self.begin_stmt_savepoint().await?;
            let res = self
                .session
                .dispatch(
                    |op_id, reply| Command::Fetch {
                        op_id,
                        sql,
                        parameters,
                        limit,
                        in_transaction: true,
                        reply,
                    },
                    ErrorKind::WriteOutcomeUnknown,
                    Some(self.session.poison_flag()),
                )
                .await;
            self.sync_poison();
            match res {
                Ok(rows) => {
                    self.release_stmt_savepoint(&sp).await?;
                    Ok(Box::new(BufferedReader::new(rows)) as Box<dyn Reader + 'a>)
                }
                Err(err) => {
                    let _ = self.rollback_stmt_savepoint(&sp).await;
                    if poisons_transaction(err.kind()) {
                        self.poisoned = true;
                    }
                    Err(err)
                }
            }
        })
    }

    fn preflight_trusted_script(&self, sql: &str) -> Result<(), DbError> {
        if self.poisoned || self.session.tx_poisoned_flag.load(Ordering::Acquire) {
            return Err(DbError::new(ErrorKind::Connection));
        }
        check_trusted_script(sql)
    }

    fn execute_trusted_script_async<'a>(
        &'a mut self,
        sql: &'a str,
        mut options: QueryOptions,
    ) -> DbFuture<'a, ()> {
        Box::pin(async move {
            if self.poisoned_now() {
                return Err(DbError::new(ErrorKind::Connection));
            }
            options.prepare_script_provider(PoolDefaults::default())?;
            check_timeout(options.provider_execute_options())?;
            check_trusted_script(sql)?;
            let owned = sql.to_owned();
            let sp = self.begin_stmt_savepoint().await?;
            let res = self
                .session
                .dispatch(
                    |op_id, reply| Command::Script {
                        op_id,
                        sql: owned,
                        in_transaction: true,
                        reply,
                    },
                    ErrorKind::WriteOutcomeUnknown,
                    Some(self.session.poison_flag()),
                )
                .await;
            self.sync_poison();
            match res {
                Ok(()) => {
                    self.release_stmt_savepoint(&sp).await?;
                    Ok(())
                }
                Err(err) => {
                    let _ = self.rollback_stmt_savepoint(&sp).await;
                    if poisons_transaction(err.kind()) {
                        self.poisoned = true;
                    }
                    Err(err)
                }
            }
        })
    }

    fn commit_async(self: Box<Self>) -> DbFuture<'session, ()> {
        Box::pin(async move {
            let mut this = *self;
            this.sync_poison();
            if this.savepoints_pending() {
                this.poisoned = true;
            }
            if this.poisoned {
                let _ = this
                    .session
                    .dispatch(
                        |op_id, reply| Command::Rollback { op_id, reply },
                        ErrorKind::Connection,
                        None,
                    )
                    .await;
                this.session.in_transaction = false;
                this.session.needs_rollback = false;
                this.done = true;
                return Err(DbError::new(ErrorKind::Connection));
            }
            let res = this
                .session
                .dispatch(
                    |op_id, reply| Command::Commit { op_id, reply },
                    ErrorKind::CommitOutcomeUnknown,
                    None,
                )
                .await;
            this.session.in_transaction = false;
            this.session.needs_rollback = res.is_err();
            this.done = true;
            res
        })
    }

    fn rollback_async(self: Box<Self>) -> DbFuture<'session, ()> {
        Box::pin(async move {
            let mut this = *self;
            let res = this
                .session
                .dispatch(
                    |op_id, reply| Command::Rollback { op_id, reply },
                    ErrorKind::Connection,
                    None,
                )
                .await;
            this.session.in_transaction = false;
            this.session.needs_rollback = res.is_err();
            this.done = true;
            res
        })
    }

    fn savepoint_async<'tx>(&'tx mut self, name: &'tx str) -> DbFuture<'tx, ()> {
        Box::pin(async move {
            if self.poisoned_now() {
                return Err(DbError::new(ErrorKind::Connection));
            }
            let ident = Ident::new(name)?;
            let (sql, _, _) = savepoint_statements(Dialect::Sqlite, &ident)?;
            let res = self
                .session
                .dispatch(
                    |op_id, reply| Command::Execute {
                        op_id,
                        sql,
                        parameters: Vec::new(),
                        in_transaction: true,
                        reply,
                    },
                    ErrorKind::WriteOutcomeUnknown,
                    Some(self.session.poison_flag()),
                )
                .await;
            self.sync_poison();
            match res {
                Ok(_) => {
                    push_savepoint(&mut self.savepoint_stack, name);
                    Ok(())
                }
                Err(err) => {
                    self.poisoned = true;
                    Err(err)
                }
            }
        })
    }

    fn release_savepoint_async<'tx>(&'tx mut self, name: &'tx str) -> DbFuture<'tx, ()> {
        Box::pin(async move {
            if self.poisoned_now() {
                return Err(DbError::new(ErrorKind::Connection));
            }
            let ident = Ident::new(name)?;
            let (_, release_sql, _) = savepoint_statements(Dialect::Sqlite, &ident)?;
            let sql = release_sql.ok_or_else(|| DbError::new(ErrorKind::Unsupported))?;
            let res = self
                .session
                .dispatch(
                    |op_id, reply| Command::Execute {
                        op_id,
                        sql,
                        parameters: Vec::new(),
                        in_transaction: true,
                        reply,
                    },
                    ErrorKind::WriteOutcomeUnknown,
                    Some(self.session.poison_flag()),
                )
                .await;
            self.sync_poison();
            match res {
                Ok(_) => {
                    // SQLite `RELEASE SAVEPOINT <name>` also releases
                    // every savepoint opened after `<name>`.
                    release_savepoint_from_stack(&mut self.savepoint_stack, name);
                    Ok(())
                }
                Err(err) => {
                    self.poisoned = true;
                    Err(err)
                }
            }
        })
    }

    fn rollback_to_savepoint_async<'tx>(&'tx mut self, name: &'tx str) -> DbFuture<'tx, ()> {
        Box::pin(async move {
            let ident = Ident::new(name)?;
            let (_, _, rollback_sql) = savepoint_statements(Dialect::Sqlite, &ident)?;
            let res = self
                .session
                .dispatch(
                    |op_id, reply| Command::Execute {
                        op_id,
                        sql: rollback_sql,
                        parameters: Vec::new(),
                        in_transaction: true,
                        reply,
                    },
                    ErrorKind::WriteOutcomeUnknown,
                    Some(self.session.poison_flag()),
                )
                .await;
            self.sync_poison();
            match res {
                Ok(_) => {
                    // SQLite `ROLLBACK TO SAVEPOINT <name>` discards
                    // savepoints opened after `<name>` but keeps
                    // `<name>` itself active.
                    rollback_to_savepoint_in_stack(&mut self.savepoint_stack, name);
                    Ok(())
                }
                Err(err) => {
                    self.poisoned = true;
                    Err(err)
                }
            }
        })
    }

    fn poison(&mut self) {
        self.poisoned = true;
        self.session.tx_poisoned_flag.store(true, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// Worker loop & rusqlite execution
// ---------------------------------------------------------------------------

fn worker_main(
    target: OpenTarget,
    busy_timeout: Duration,
    pragmas: SqlitePragmas,
    open_tx: mpsc::Sender<Result<InterruptHandle, DbError>>,
    cmd_rx: mpsc::Receiver<Command>,
    active_op_id: &Arc<AtomicU64>,
    cancelled_op_id: &Arc<AtomicU64>,
) {
    let is_readonly = matches!(&target, OpenTarget::ReadOnlyFile(_));
    let conn = match target {
        OpenTarget::Memory => Connection::open_in_memory(),
        OpenTarget::ReadOnlyFile(path) => Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ),
    };
    let mut conn = match conn {
        Ok(c) => c,
        Err(err) => {
            let _ = open_tx.send(Err(map_sqlite_error(&err)));
            return;
        }
    };
    if let Err(err) = conn.busy_timeout(busy_timeout) {
        let _ = open_tx.send(Err(map_sqlite_error(&err)));
        return;
    }
    if !is_readonly {
        // Driver-specific `options` pragmas. Every string value was
        // matched against a fixed allowlist during config parsing; the
        // matches below re-validate defensively so no caller-supplied
        // text can ever reach the PRAGMA statement.
        let foreign_keys = if pragmas.foreign_keys() == Some(false) {
            "OFF"
        } else {
            "ON"
        };
        if let Err(err) = conn.pragma_update(None, "foreign_keys", foreign_keys) {
            let _ = open_tx.send(Err(map_sqlite_error(&err)));
            return;
        }
        if let Some(mode) = pragmas.journal_mode() {
            let mode = match mode {
                "WAL" | "DELETE" | "TRUNCATE" | "PERSIST" | "MEMORY" | "OFF" => mode,
                _ => {
                    let _ = open_tx.send(Err(DbError::new(ErrorKind::InvalidArgument)));
                    return;
                }
            };
            let sql = format!("PRAGMA journal_mode={mode}");
            if let Err(err) = conn.query_row(&sql, [], |_| Ok(())) {
                let _ = open_tx.send(Err(map_sqlite_error(&err)));
                return;
            }
        }
        if let Some(level) = pragmas.synchronous() {
            let level = match level {
                "OFF" | "NORMAL" | "FULL" | "EXTRA" => level,
                _ => {
                    let _ = open_tx.send(Err(DbError::new(ErrorKind::InvalidArgument)));
                    return;
                }
            };
            if let Err(err) = conn.pragma_update(None, "synchronous", level) {
                let _ = open_tx.send(Err(map_sqlite_error(&err)));
                return;
            }
        }
        if let Some(size) = pragmas.cache_size()
            && let Err(err) = conn.pragma_update(None, "cache_size", size.to_string())
        {
            let _ = open_tx.send(Err(map_sqlite_error(&err)));
            return;
        }
    }
    let interrupt = conn.get_interrupt_handle();
    let p_active = Arc::clone(active_op_id);
    let p_cancelled = Arc::clone(cancelled_op_id);
    if let Err(err) = conn.progress_handler(
        1000,
        Some(move || {
            let cur = p_active.load(Ordering::Acquire);
            cur != 0 && p_cancelled.load(Ordering::Acquire) == cur
        }),
    ) {
        let _ = open_tx.send(Err(map_sqlite_error(&err)));
        return;
    }
    if open_tx.send(Ok(interrupt)).is_err() {
        return;
    }

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            Command::EnsureAutocommit { reply } => {
                if !conn.is_autocommit() {
                    let _ = conn.execute_batch("ROLLBACK");
                }
                let _ = reply.send(());
            }
            Command::SetBusyTimeout {
                op_id,
                timeout,
                reply,
            } => {
                let res = run_op(op_id, active_op_id, cancelled_op_id, || {
                    conn.busy_timeout(timeout).map_err(|e| map_sqlite_error(&e))
                });
                let _ = reply.send(res);
            }
            Command::Begin {
                op_id,
                immediate,
                reply,
            } => {
                let res = run_op(op_id, active_op_id, cancelled_op_id, || {
                    let sql = if immediate {
                        "BEGIN IMMEDIATE"
                    } else {
                        "BEGIN"
                    };
                    conn.execute_batch(sql).map_err(|e| map_sqlite_error(&e))
                });
                let _ = reply.send(res);
            }
            Command::Commit { op_id, reply } => {
                let res = run_op(op_id, active_op_id, cancelled_op_id, || {
                    conn.execute_batch("COMMIT")
                        .map_err(|_| DbError::new(ErrorKind::CommitOutcomeUnknown))
                });
                let _ = reply.send(res);
            }
            Command::Rollback { op_id, reply } => {
                let res = run_op(op_id, active_op_id, cancelled_op_id, || {
                    if conn.is_autocommit() {
                        Ok(())
                    } else {
                        conn.execute_batch("ROLLBACK")
                            .map_err(|_| DbError::new(ErrorKind::Connection))
                    }
                });
                let _ = reply.send(res);
            }
            Command::Execute {
                op_id,
                sql,
                parameters,
                in_transaction,
                reply,
            } => {
                let res = run_op(op_id, active_op_id, cancelled_op_id, || {
                    run_execute(&conn, &sql, &parameters, in_transaction)
                });
                let _ = reply.send(res);
            }
            Command::Fetch {
                op_id,
                sql,
                parameters,
                limit,
                in_transaction,
                reply,
            } => {
                let res = run_op(op_id, active_op_id, cancelled_op_id, || {
                    run_fetch(&conn, &sql, &parameters, limit, in_transaction)
                });
                let _ = reply.send(res);
            }
            Command::Script {
                op_id,
                sql,
                in_transaction,
                reply,
            } => {
                let res = run_op(op_id, active_op_id, cancelled_op_id, || {
                    run_script(&conn, &sql, in_transaction, op_id, cancelled_op_id)
                });
                let _ = reply.send(res);
            }
        }
    }

    if !conn.is_autocommit() {
        let _ = conn.execute_batch("ROLLBACK");
    }
}

fn run_op<T>(
    op_id: u64,
    active_op_id: &AtomicU64,
    cancelled_op_id: &AtomicU64,
    f: impl FnOnce() -> Result<T, DbError>,
) -> Result<T, DbError> {
    if cancelled_op_id.load(Ordering::Acquire) == op_id {
        return Err(DbError::new(ErrorKind::Cancelled));
    }
    active_op_id.store(op_id, Ordering::Release);
    let res = f();
    active_op_id.store(0, Ordering::Release);
    res
}

fn run_execute(
    connection: &Connection,
    sql: &str,
    parameters: &[Value],
    in_transaction: bool,
) -> Result<u64, DbError> {
    let result = (|| {
        let mut statement = connection
            .prepare_cached(sql)
            .map_err(|error| map_write_error(&error))?;
        bind_parameters(&mut statement, parameters)?;
        // A read-only statement (SELECT/PRAGMA read/WITH...SELECT) cannot have
        // dispatched a write, so `ExecuteReturnedResults` from `execute()` is a
        // plain invalid-argument misuse ("use query()"), not an unknown write
        // outcome. A writing statement with RETURNING keeps the conservative
        // `WriteOutcomeUnknown` mapping because it may already have applied.
        let readonly = statement.readonly();
        let changed = statement.raw_execute().map_err(|error| {
            if readonly && matches!(error, SqliteError::ExecuteReturnedResults) {
                map_sqlite_error(&error)
            } else {
                map_write_error(&error)
            }
        })?;
        u64::try_from(changed).map_err(|_| DbError::new(ErrorKind::Overflow))
    })();
    if in_transaction && connection.is_autocommit() {
        return Err(DbError::new(ErrorKind::Connection));
    }
    result
}

fn run_fetch(
    connection: &Connection,
    sql: &str,
    parameters: &[Value],
    limit: RowLimit,
    in_transaction: bool,
) -> Result<Vec<Row>, DbError> {
    let result = (|| {
        let mut statement = connection
            .prepare_cached(sql)
            .map_err(|error| map_write_error(&error))?;
        bind_parameters(&mut statement, parameters)?;
        let columns: Vec<(String, DbType)> = statement
            .columns()
            .map(|column| (column.name().to_owned(), null_type(column.decl_type())))
            .collect();
        if columns.len() > limit.max_columns() {
            return Err(DbError::new(ErrorKind::Overflow));
        }
        let shared_names: Arc<[Arc<str>]> = columns
            .iter()
            .map(|(name, _)| Arc::<str>::from(name.as_str()))
            .collect();
        let column_name_bytes = columns
            .iter()
            .try_fold(0usize, |total, (name, _)| total.checked_add(name.len()))
            .ok_or_else(|| DbError::new(ErrorKind::Overflow))?;

        let mut rows = statement.raw_query();
        let mut result = Vec::new();
        let mut bytes = 0usize;
        while let Some(row) = rows.next().map_err(|error| map_write_error(&error))? {
            if result.len() == limit.rows() {
                return Err(DbError::new(ErrorKind::Overflow));
            }
            result.push(materialize_row(
                row,
                &columns,
                &shared_names,
                column_name_bytes,
                &mut bytes,
                limit.bytes(),
            )?);
        }
        Ok(result)
    })();
    if in_transaction && connection.is_autocommit() {
        return Err(DbError::new(ErrorKind::Connection));
    }
    result
}

fn run_script(
    connection: &Connection,
    sql: &str,
    in_transaction: bool,
    op_id: u64,
    cancelled_op_id: &AtomicU64,
) -> Result<(), DbError> {
    let unknown = || DbError::new(ErrorKind::WriteOutcomeUnknown);
    let mut batch = Batch::new(connection, sql);
    loop {
        if cancelled_op_id.load(Ordering::Acquire) == op_id {
            return Err(unknown());
        }
        let Some(mut statement) = batch.next().map_err(|_| unknown())? else {
            break;
        };
        if cancelled_op_id.load(Ordering::Acquire) == op_id {
            return Err(unknown());
        }
        statement.raw_query().next().map_err(|_| unknown())?;
    }
    if (!in_transaction && !connection.is_autocommit())
        || (in_transaction && connection.is_autocommit())
    {
        return Err(DbError::new(ErrorKind::Connection));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers shared with read-only SQLite migration inspection
// ---------------------------------------------------------------------------

fn check_timeout(options: ExecuteOptions) -> Result<(), DbError> {
    if options.timeout_ms.is_some() {
        Err(DbError::new(ErrorKind::Unsupported))
    } else {
        Ok(())
    }
}

fn busy_timeout_assignment_ms(sql: &str) -> Option<u64> {
    let normalized = sql.trim().to_ascii_lowercase();
    let value = normalized.strip_prefix("pragma busy_timeout =")?;
    let value = value.strip_suffix(';').unwrap_or(value).trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        value
            .parse::<u64>()
            .ok()
            .filter(|&ms| ms > 0 && ms <= i32::MAX as u64)
    } else {
        None
    }
}

pub(crate) fn map_sqlite_error(error: &SqliteError) -> DbError {
    if let Some(sqlite) = error.sqlite_error() {
        return map_sqlite_code(sqlite.code, sqlite.extended_code);
    }
    match error {
        SqliteError::FromSqlConversionFailure(..)
        | SqliteError::IntegralValueOutOfRange(..)
        | SqliteError::Utf8Error(..)
        | SqliteError::InvalidColumnIndex(_)
        | SqliteError::InvalidColumnName(_)
        | SqliteError::InvalidColumnType(..)
        | SqliteError::StatementChangedRows(_) => DbError::new(ErrorKind::Decode),
        SqliteError::InvalidParameterName(_)
        | SqliteError::InvalidParameterCount(..)
        | SqliteError::ExecuteReturnedResults
        | SqliteError::NulError(_)
        | SqliteError::InvalidPath(_)
        | SqliteError::ToSqlConversionFailure(_)
        | SqliteError::InvalidQuery
        | SqliteError::MultipleStatement
        | SqliteError::SqliteSingleThreadedMode => DbError::new(ErrorKind::InvalidArgument),
        SqliteError::QueryReturnedNoRows => DbError::new(ErrorKind::NoRows),
        SqliteError::QueryReturnedMoreThanOneRow => DbError::new(ErrorKind::TooManyRows),
        _ => DbError::new(ErrorKind::Connection),
    }
}

fn map_sqlite_code(code: ErrorCode, extended_code: i32) -> DbError {
    if extended_code & 0xff == 19 {
        return match extended_code {
            2067 | 1555 | 2579 => DbError::constraint(ConstraintKind::Unique),
            787 => DbError::constraint(ConstraintKind::ForeignKey),
            1299 => DbError::constraint(ConstraintKind::NotNull),
            275 => DbError::constraint(ConstraintKind::Check),
            _ => DbError::new(ErrorKind::Constraint),
        };
    }
    let kind = match code {
        ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => ErrorKind::Busy,
        ErrorCode::OperationInterrupted => ErrorKind::Cancelled,
        ErrorCode::ConstraintViolation => ErrorKind::Constraint,
        ErrorCode::TooBig => ErrorKind::Overflow,
        ErrorCode::TypeMismatch => ErrorKind::Decode,
        ErrorCode::ApiMisuse | ErrorCode::ParameterOutOfRange => ErrorKind::InvalidArgument,
        // SQLITE_ERROR (1) covers syntax errors and missing tables/columns;
        // the statement never dispatched, mirroring the published provider.
        ErrorCode::Unknown if extended_code & 0xff == 1 => ErrorKind::InvalidArgument,
        ErrorCode::AuthorizationForStatementDenied | ErrorCode::NoLargeFileSupport => {
            ErrorKind::Unsupported
        }
        _ => ErrorKind::Connection,
    };
    DbError::new(kind)
}

fn map_write_error(error: &SqliteError) -> DbError {
    let mapped = map_sqlite_error(error);
    if matches!(error, SqliteError::ExecuteReturnedResults)
        || matches!(
            mapped.kind(),
            ErrorKind::Connection
                | ErrorKind::Timeout
                | ErrorKind::Cancelled
                | ErrorKind::Decode
                | ErrorKind::Overflow
        )
    {
        DbError::new(ErrorKind::WriteOutcomeUnknown)
    } else {
        mapped
    }
}

fn bind_parameters(statement: &mut Statement<'_>, parameters: &[Value]) -> Result<(), DbError> {
    for (offset, value) in parameters.iter().enumerate() {
        let index = offset + 1;
        let result = match value {
            Value::Null(_) => statement.raw_bind_parameter(index, Option::<i64>::None),
            Value::Bool(value) => statement.raw_bind_parameter(index, i64::from(*value)),
            Value::I64(value) => statement.raw_bind_parameter(index, *value),
            Value::F64(value) => statement.raw_bind_parameter(index, *value),
            Value::Text(value) | Value::Decimal(value) | Value::Json(value) => {
                statement.raw_bind_parameter(index, value.as_str())
            }
            Value::Bytes(value) => statement.raw_bind_parameter(index, value.as_slice()),
            Value::Uuid(bytes) => {
                statement.raw_bind_parameter(index, wire::format_uuid_bytes(bytes))
            }
            Value::Date(days) => {
                let text = wire::format_unix_date(*days)
                    .ok_or_else(|| DbError::new(ErrorKind::InvalidArgument))?;
                statement.raw_bind_parameter(index, text)
            }
            Value::Timestamp(micros) => {
                let text = wire::format_unix_timestamp(*micros)
                    .ok_or_else(|| DbError::new(ErrorKind::InvalidArgument))?;
                statement.raw_bind_parameter(index, text)
            }
            Value::TimestampTz(micros) => {
                let text = wire::format_unix_timestamptz(*micros)
                    .ok_or_else(|| DbError::new(ErrorKind::InvalidArgument))?;
                statement.raw_bind_parameter(index, text)
            }
            // `Value` is `#[non_exhaustive]` in neotales-dbapi 0.1; future
            // variants bind as SQL NULL.
            _ => statement.raw_bind_parameter(index, Option::<i64>::None),
        };
        result.map_err(|error| map_sqlite_error(&error))?;
    }
    Ok(())
}

fn value_ref_bytes(value: ValueRef<'_>) -> usize {
    match value {
        ValueRef::Null => 0,
        ValueRef::Integer(_) | ValueRef::Real(_) => 8,
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => bytes.len(),
    }
}

fn materialize_row(
    row: &rusqlite::Row<'_>,
    columns: &[(String, DbType)],
    shared_names: &Arc<[Arc<str>]>,
    names_bytes: usize,
    total_bytes: &mut usize,
    byte_limit: usize,
) -> Result<Row, DbError> {
    let prev_bytes = *total_bytes;
    let mut row_bytes = names_bytes;
    for index in 0..columns.len() {
        let raw = row.get_ref(index).map_err(|e| map_sqlite_error(&e))?;
        row_bytes = row_bytes
            .checked_add(value_ref_bytes(raw))
            .ok_or_else(|| DbError::new(ErrorKind::Overflow))?;
    }
    let projected = prev_bytes
        .checked_add(row_bytes)
        .ok_or_else(|| DbError::new(ErrorKind::Overflow))?;
    if projected > byte_limit {
        return Err(DbError::new(ErrorKind::Overflow));
    }

    let mut values = Vec::with_capacity(columns.len());
    for (index, (_, declared)) in columns.iter().enumerate() {
        let raw = row.get_ref(index).map_err(|e| map_sqlite_error(&e))?;
        values.push(decode_value(raw, *declared)?);
    }
    let materialized = Row::from_shared(Arc::clone(shared_names), values)?;
    let actual_total = prev_bytes
        .checked_add(materialized.encoded_bytes()?)
        .ok_or_else(|| DbError::new(ErrorKind::Overflow))?;
    if actual_total > byte_limit {
        return Err(DbError::new(ErrorKind::Overflow));
    }
    *total_bytes = actual_total;
    Ok(materialized)
}

fn decode_value(raw: ValueRef<'_>, null_type: DbType) -> Result<Value, DbError> {
    match raw {
        ValueRef::Null => Ok(Value::Null(null_type)),
        ValueRef::Integer(value) => {
            if null_type == DbType::Decimal {
                return Ok(Value::Decimal(value.to_string()));
            }
            Ok(Value::I64(value))
        }
        ValueRef::Real(value) => {
            if null_type == DbType::Decimal && value.is_finite() {
                let text = value.to_string();
                if wire::validate_decimal_str(&text) {
                    return Ok(Value::Decimal(text));
                }
            }
            Ok(Value::F64(value))
        }
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes).map_err(|_| DbError::new(ErrorKind::Decode))?;
            let converted = match null_type {
                DbType::Uuid => wire::parse_uuid_str(text).map(Value::Uuid),
                DbType::Date => wire::parse_iso_date(text).map(Value::Date),
                DbType::Timestamp => wire::parse_iso_timestamp(text).map(Value::Timestamp),
                DbType::TimestampTz => wire::parse_iso_timestamptz(text).map(Value::TimestampTz),
                DbType::Decimal if wire::validate_decimal_str(text) => {
                    Some(Value::Decimal(text.to_owned()))
                }
                DbType::Json if wire::validate_json_str(text) => Some(Value::Json(text.to_owned())),
                _ => None,
            };
            Ok(converted.unwrap_or_else(|| Value::Text(text.to_owned())))
        }
        ValueRef::Blob(bytes) => Ok(Value::Bytes(bytes.to_vec())),
    }
}

fn null_type(declared: Option<&str>) -> DbType {
    let Some(name) = declared else {
        return DbType::Text;
    };
    let name = name.to_ascii_uppercase();
    if name.contains("INT") {
        DbType::I64
    } else if name.contains("REAL") || name.contains("FLOA") || name.contains("DOUB") {
        DbType::F64
    } else if name.contains("BLOB") {
        DbType::Bytes
    } else if name.contains("BOOL") {
        DbType::Bool
    } else if name.contains("UUID") {
        DbType::Uuid
    } else if name.contains("TIMESTAMPTZ") || name.contains("WITH TIME ZONE") {
        DbType::TimestampTz
    } else if name.contains("TIMESTAMP") || name.contains("DATETIME") {
        DbType::Timestamp
    } else if name.contains("DATE") {
        DbType::Date
    } else if name.contains("DECIMAL") || name.contains("NUMERIC") {
        DbType::Decimal
    } else if name.contains("JSON") {
        DbType::Json
    } else {
        DbType::Text
    }
}

// ---------------------------------------------------------------------------
// SQLite lexical checks (matching neotales-dbapi-sqlite contract)
// ---------------------------------------------------------------------------

fn check_sql(sql: &str) -> Result<(), DbError> {
    if sql.as_bytes().contains(&0) {
        Err(DbError::new(ErrorKind::InvalidArgument))
    } else {
        Ok(())
    }
}

/// Trusted-script gate shared by `:memory:` session/transaction paths.
///
/// Mirrors `neotales-dbapi-sqlite` 0.1.1 exactly: run
/// `neotales_dbapi::trusted_sql::preflight(sql, Dialect::Sqlite)` (rejecting
/// `PRAGMA`/`ATTACH`/`DETACH`/`load_extension`, transaction control, and
/// empty scripts) in addition to the NUL-byte `check_sql`.
fn check_trusted_script(sql: &str) -> Result<(), DbError> {
    neotales_dbapi::trusted_sql::preflight(sql, Dialect::Sqlite)?;
    check_sql(sql)
}

fn check_one_statement(sql: &str) -> Result<(), DbError> {
    #[derive(Clone, Copy)]
    enum State {
        Normal,
        Single,
        Double,
        Backtick,
        Bracket,
        LineComment,
        BlockComment,
    }
    let bytes = sql.as_bytes();
    let mut state = State::Normal;
    let mut index = 0;
    let mut has_code = false;
    let mut terminated = false;
    while index < bytes.len() {
        let byte = bytes[index];
        match state {
            State::Normal => match byte {
                b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' => {}
                b'-' if bytes.get(index + 1) == Some(&b'-') => {
                    state = State::LineComment;
                    index += 1;
                }
                b'/' if bytes.get(index + 1) == Some(&b'*') => {
                    state = State::BlockComment;
                    index += 1;
                }
                b';' => {
                    if !terminated {
                        if !has_code {
                            return Err(DbError::new(ErrorKind::InvalidArgument));
                        }
                        terminated = true;
                    }
                }
                b'\'' | b'"' | b'`' | b'[' => {
                    if terminated {
                        return Err(DbError::new(ErrorKind::InvalidArgument));
                    }
                    has_code = true;
                    state = match byte {
                        b'\'' => State::Single,
                        b'"' => State::Double,
                        b'`' => State::Backtick,
                        _ => State::Bracket,
                    };
                }
                _ => {
                    if terminated {
                        return Err(DbError::new(ErrorKind::InvalidArgument));
                    }
                    has_code = true;
                }
            },
            State::Single if byte == b'\'' => {
                if bytes.get(index + 1) == Some(&b'\'') {
                    index += 1;
                } else {
                    state = State::Normal;
                }
            }
            State::Double if byte == b'"' => {
                if bytes.get(index + 1) == Some(&b'"') {
                    index += 1;
                } else {
                    state = State::Normal;
                }
            }
            State::Backtick if byte == b'`' => {
                if bytes.get(index + 1) == Some(&b'`') {
                    index += 1;
                } else {
                    state = State::Normal;
                }
            }
            State::Bracket if byte == b']' => state = State::Normal,
            State::LineComment if byte == b'\n' => state = State::Normal,
            State::BlockComment if byte == b'*' && bytes.get(index + 1) == Some(&b'/') => {
                state = State::Normal;
                index += 1;
            }
            _ => {}
        }
        index += 1;
    }
    if !matches!(state, State::Normal | State::LineComment) || !has_code {
        return Err(DbError::new(ErrorKind::InvalidArgument));
    }
    Ok(())
}

fn leading_command(sql: &str) -> Result<&[u8], DbError> {
    let bytes = sql.as_bytes();
    let mut index = 0;
    loop {
        while bytes
            .get(index)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c'))
        {
            index += 1;
        }
        if bytes.get(index..index + 2) == Some(b"--") {
            index += 2;
            while bytes.get(index).is_some_and(|byte| *byte != b'\n') {
                index += 1;
            }
            continue;
        }
        if bytes.get(index..index + 2) == Some(b"/*") {
            index += 2;
            while index + 1 < bytes.len() && bytes.get(index..index + 2) != Some(b"*/") {
                index += 1;
            }
            if index + 1 >= bytes.len() {
                return Err(DbError::new(ErrorKind::InvalidArgument));
            }
            index += 2;
            continue;
        }
        break;
    }
    if !bytes.get(index).is_some_and(u8::is_ascii_alphabetic) {
        return Err(DbError::new(ErrorKind::InvalidArgument));
    }
    let start = index;
    while bytes
        .get(index)
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        index += 1;
    }
    Ok(&bytes[start..index])
}

fn check_not_transaction_control(sql: &str) -> Result<(), DbError> {
    let token = leading_command(sql)?;
    if token.eq_ignore_ascii_case(b"BEGIN")
        || token.eq_ignore_ascii_case(b"COMMIT")
        || token.eq_ignore_ascii_case(b"END")
        || token.eq_ignore_ascii_case(b"ROLLBACK")
        || token.eq_ignore_ascii_case(b"SAVEPOINT")
        || token.eq_ignore_ascii_case(b"RELEASE")
    {
        Err(DbError::new(ErrorKind::InvalidArgument))
    } else {
        Ok(())
    }
}

fn check_arity(sql: &str, parameters: &[Parameter]) -> Result<(), DbError> {
    #[derive(Clone, Copy)]
    enum State {
        Normal,
        Single,
        Double,
        Backtick,
        Bracket,
        LineComment,
        BlockComment,
    }
    let bytes = sql.as_bytes();
    let mut state = State::Normal;
    let mut index = 0;
    let mut maximum = 0usize;
    let mut indexed = false;
    let mut anonymous = false;
    while index < bytes.len() {
        let byte = bytes[index];
        match state {
            State::Normal => match byte {
                b'\'' => state = State::Single,
                b'"' => state = State::Double,
                b'`' => state = State::Backtick,
                b'[' => state = State::Bracket,
                b'-' if bytes.get(index + 1) == Some(&b'-') => {
                    state = State::LineComment;
                    index += 1;
                }
                b'/' if bytes.get(index + 1) == Some(&b'*') => {
                    state = State::BlockComment;
                    index += 1;
                }
                b'?' => {
                    index += 1;
                    let start = index;
                    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                        index += 1;
                    }
                    let number = if index > start {
                        indexed = true;
                        std::str::from_utf8(&bytes[start..index])
                            .ok()
                            .and_then(|digits| digits.parse::<usize>().ok())
                            .ok_or_else(|| DbError::new(ErrorKind::InvalidArgument))?
                    } else {
                        anonymous = true;
                        maximum
                            .checked_add(1)
                            .ok_or_else(|| DbError::new(ErrorKind::InvalidArgument))?
                    };
                    if number == 0 {
                        return Err(DbError::new(ErrorKind::InvalidArgument));
                    }
                    maximum = maximum.max(number);
                    continue;
                }
                b':' | b'@' | b'$' => return Err(DbError::new(ErrorKind::Unsupported)),
                _ => {}
            },
            State::Single if byte == b'\'' => {
                if bytes.get(index + 1) == Some(&b'\'') {
                    index += 1;
                } else {
                    state = State::Normal;
                }
            }
            State::Double if byte == b'"' => {
                if bytes.get(index + 1) == Some(&b'"') {
                    index += 1;
                } else {
                    state = State::Normal;
                }
            }
            State::Backtick if byte == b'`' => state = State::Normal,
            State::Bracket if byte == b']' => state = State::Normal,
            State::LineComment if byte == b'\n' => state = State::Normal,
            State::BlockComment if byte == b'*' && bytes.get(index + 1) == Some(&b'/') => {
                state = State::Normal;
                index += 1;
            }
            _ => {}
        }
        index += 1;
    }
    if indexed && anonymous {
        return Err(DbError::new(ErrorKind::InvalidArgument));
    }
    if maximum == parameters.len() {
        Ok(())
    } else {
        Err(DbError::new(ErrorKind::InvalidArgument))
    }
}

#[cfg(test)]
mod tests {
    use super::AsyncLock;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake, Waker};

    struct CountWake(AtomicUsize);
    impl Wake for CountWake {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn async_lock_cancel_woken_waiter_does_not_starve_subsequent_waiters() {
        let lock = Arc::new(AsyncLock::new());
        let w1 = Arc::new(CountWake(AtomicUsize::new(0)));
        let w2 = Arc::new(CountWake(AtomicUsize::new(0)));
        let w3 = Arc::new(CountWake(AtomicUsize::new(0)));
        let waker1 = Waker::from(Arc::clone(&w1));
        let waker2 = Waker::from(Arc::clone(&w2));
        let waker3 = Waker::from(Arc::clone(&w3));

        // Task 1 acquires the lock.
        let mut f1 = lock.lock();
        let mut cx1 = Context::from_waker(&waker1);
        let guard1 = match Pin::new(&mut f1).poll(&mut cx1) {
            Poll::Ready(g) => g,
            Poll::Pending => panic!("first lock acquisition should succeed immediately"),
        };

        // Task 2 and Task 3 both queue up as waiters.
        let mut f2 = lock.lock();
        let mut cx2 = Context::from_waker(&waker2);
        assert!(Pin::new(&mut f2).poll(&mut cx2).is_pending());

        let mut f3 = lock.lock();
        let mut cx3 = Context::from_waker(&waker3);
        assert!(Pin::new(&mut f3).poll(&mut cx3).is_pending());

        // Task 1 unlocks, then Task 2 is dropped/cancelled BEFORE being polled again.
        drop(guard1);
        drop(f2);

        // Task 3 must have been woken and must acquire the lock when polled.
        assert!(w3.0.load(Ordering::Relaxed) >= 1);
        let guard3 = match Pin::new(&mut f3).poll(&mut cx3) {
            Poll::Ready(g) => g,
            Poll::Pending => panic!("subsequent waiter must not starve after cancelled waiter"),
        };
        drop(guard3);
    }

    #[test]
    fn dispatch_cancel_guard_poisons_flag_only_when_incomplete() {
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        {
            let mut guard = super::DispatchCancelGuard {
                poison: Some(std::sync::Arc::clone(&flag)),
                completed: false,
            };
            guard.completed = true;
        }
        assert!(
            !flag.load(Ordering::Relaxed),
            "completed dispatch must not poison"
        );
        {
            let _guard = super::DispatchCancelGuard {
                poison: Some(std::sync::Arc::clone(&flag)),
                completed: false,
            };
        }
        assert!(
            flag.load(Ordering::Relaxed),
            "dropped in-flight dispatch must poison"
        );
    }

    #[test]
    fn cancelled_lock_waiters_do_not_accumulate() {
        let lock = Arc::new(AsyncLock::new());
        let waker = Waker::from(Arc::new(CountWake(AtomicUsize::new(0))));
        let mut cx = Context::from_waker(&waker);
        let mut holder = lock.lock();
        let guard = match Pin::new(&mut holder).poll(&mut cx) {
            Poll::Ready(g) => g,
            Poll::Pending => panic!("holder should acquire"),
        };
        for _ in 0..16 {
            let mut waiter = lock.lock();
            assert!(Pin::new(&mut waiter).poll(&mut cx).is_pending());
            drop(waiter);
        }
        assert_eq!(
            lock.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .waiters
                .len(),
            0,
            "cancelled waiters must be removed from the queue"
        );
        drop(guard);
        let mut next = lock.lock();
        assert!(
            matches!(Pin::new(&mut next).poll(&mut cx), Poll::Ready(_)),
            "lock must remain usable after cancelled waiters"
        );
    }

    #[test]
    fn cancelling_one_of_two_waiters_sharing_a_waker_keeps_the_other() {
        let lock = Arc::new(AsyncLock::new());
        let holder_waker = Waker::from(Arc::new(CountWake(AtomicUsize::new(0))));
        let shared = Arc::new(CountWake(AtomicUsize::new(0)));
        let shared_waker = Waker::from(Arc::clone(&shared));
        let mut cx_holder = Context::from_waker(&holder_waker);
        let mut cx_shared = Context::from_waker(&shared_waker);

        let mut holder = lock.lock();
        let guard = match Pin::new(&mut holder).poll(&mut cx_holder) {
            Poll::Ready(guard) => guard,
            Poll::Pending => panic!("holder should acquire"),
        };

        // Two distinct waiters sharing the SAME waker.
        let mut waiter1 = lock.lock();
        assert!(Pin::new(&mut waiter1).poll(&mut cx_shared).is_pending());
        let mut waiter2 = lock.lock();
        assert!(Pin::new(&mut waiter2).poll(&mut cx_shared).is_pending());
        assert_eq!(
            lock.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .waiters
                .len(),
            2,
            "distinct waiters must not be deduplicated by shared waker"
        );

        // Cancel waiter #1, then unlock: waiter #2 must still be woken.
        drop(waiter1);
        let before = shared.0.load(Ordering::Relaxed);
        drop(guard);
        assert!(
            shared.0.load(Ordering::Relaxed) > before,
            "surviving waiter sharing the waker must still be woken after sibling cancel"
        );
        let guard2 = match Pin::new(&mut waiter2).poll(&mut cx_shared) {
            Poll::Ready(guard) => guard,
            Poll::Pending => panic!("surviving waiter must acquire after sibling cancel"),
        };
        drop(guard2);
    }

    #[test]
    fn begin_tx_arms_rollback_before_begin_dispatch_completes() {
        let pool =
            super::InMemorySqlitePool::open(std::time::Duration::from_secs(5)).expect("pool opens");
        let (sender, _rx) = std::sync::mpsc::channel();
        let mut session = super::InMemorySession {
            pool: Arc::clone(&pool),
            sender,
            _guard: super::AsyncLockGuard {
                lock: Arc::clone(&pool.gate),
            },
            in_transaction: false,
            needs_rollback: false,
            tx_poisoned_flag: Arc::new(AtomicBool::new(false)),
            stmt_counter: std::sync::atomic::AtomicU64::new(1),
        };
        let waker = Waker::from(Arc::new(CountWake(AtomicUsize::new(0))));
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(session.begin_tx(false));
        // The BEGIN command is queued to the (never-drained) dummy channel,
        // so the future must stay pending -- but rollback is already armed.
        assert!(
            Pin::new(&mut fut).poll(&mut cx).is_pending(),
            "begin with no worker draining must stay pending"
        );
        drop(fut);
        assert!(
            session.needs_rollback,
            "dropping begin_tx after dispatch must leave rollback armed for the next operation"
        );
    }

    #[test]
    fn savepoint_stack_release_outer_removes_inner_and_rollback_to_keeps_named() {
        // `SAVEPOINT a; SAVEPOINT b; RELEASE SAVEPOINT a` removes both
        // `a` and the nested `b` (SQLite semantics), so a following
        // COMMIT must not be rejected as savepoints-pending. Names are
        // matched case-insensitively.
        let mut stack: Vec<String> = Vec::new();
        super::push_savepoint(&mut stack, "A");
        super::push_savepoint(&mut stack, "b");
        assert_eq!(stack, ["a", "b"]);
        super::release_savepoint_from_stack(&mut stack, "a");
        assert!(
            stack.is_empty(),
            "RELEASE of the outer savepoint must clear nested savepoints too: {stack:?}"
        );

        // `SAVEPOINT a; SAVEPOINT b; ROLLBACK TO SAVEPOINT a` discards
        // `b` but keeps `a` active; releasing `a` afterwards clears all.
        let mut stack: Vec<String> = Vec::new();
        super::push_savepoint(&mut stack, "a");
        super::push_savepoint(&mut stack, "B");
        super::rollback_to_savepoint_in_stack(&mut stack, "A");
        assert_eq!(
            stack,
            ["a"],
            "ROLLBACK TO must keep the named savepoint active: {stack:?}"
        );
        super::release_savepoint_from_stack(&mut stack, "a");
        assert!(stack.is_empty(), "stack must be empty after release");

        // Duplicate names: release/rollback target the topmost match.
        let mut stack: Vec<String> = Vec::new();
        super::push_savepoint(&mut stack, "x");
        super::push_savepoint(&mut stack, "y");
        super::push_savepoint(&mut stack, "X");
        super::rollback_to_savepoint_in_stack(&mut stack, "x");
        assert_eq!(stack, ["x", "y", "x"]);
        super::release_savepoint_from_stack(&mut stack, "x");
        assert_eq!(stack, ["x", "y"]);
    }
}
