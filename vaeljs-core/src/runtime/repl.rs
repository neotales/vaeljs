//! V8 REPL session adapter.
//!
//! Owns the shared policy planner, private realm helper roots, interrupt state,
//! and the owner-thread event-loop drive. Guest values never cross the Rust
//! boundary: the private JS helper commits cells and returns bounded plain text
//! plus a semantic style role.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use deno_core::JsRuntime;
use deno_core::PollEventLoopOptions;
use deno_core::error::CoreError;
use deno_core::error::CoreErrorKind;
use deno_core::v8;
use vaeljs_module_policy::repl::{
    CompletionKind, CompletionQuery, Diagnostic, InterruptHandle, Origin, Palette, PreparedTurn,
    Probe, REPL_ERROR, REPL_SESSION_LIMIT, REPL_SYNTAX, Session, SessionMetadata, StyleRole,
    TurnDisposition, TurnOptions, TurnOutcome, TurnPlanner, validate_completion_result,
};

use super::{Error, LifecycleState, ProcessExitState, Runtime};

const UNSETTLED_ROOT: &str = "turn promise could not settle";

#[derive(Clone)]
struct V8Interrupt {
    cancelled: Arc<AtomicBool>,
    armed: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
    isolate: v8::IsolateHandle,
}

impl V8Interrupt {
    fn arm(&self) {
        self.cancelled.store(false, Ordering::Release);
        self.armed.store(true, Ordering::Release);
    }

    fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
    }

    fn interrupt(&self) {
        if !self.armed.load(Ordering::Acquire) {
            return;
        }
        if !self.cancelled.swap(true, Ordering::AcqRel) {
            self.notify.notify_one();
            self.isolate.terminate_execution();
        }
    }
}

struct HelperRoots {
    helper: Option<v8::Global<v8::Object>>,
    invoke: Option<v8::Global<v8::Function>>,
    commit_success: Option<v8::Global<v8::Function>>,
    commit_failure: Option<v8::Global<v8::Function>>,
    complete: Option<v8::Global<v8::Function>>,
}

impl HelperRoots {
    fn clear(&mut self) {
        self.helper.take();
        self.invoke.take();
        self.commit_success.take();
        self.commit_failure.take();
        self.complete.take();
    }
}

#[derive(Clone)]
struct RootsSnapshot {
    invoke: v8::Global<v8::Function>,
    commit_success: v8::Global<v8::Function>,
    commit_failure: v8::Global<v8::Function>,
}

/// Consuming REPL session on the V8 engine.
///
/// The type is not `Send`; call it from the thread that owns the isolate. Only
/// an [`InterruptHandle`] clone may be invoked from another thread. Ordinary
/// JavaScript exceptions are returned as turn dispositions, never as `Err`;
/// `Err` is reserved for infrastructure failure. A hard interrupt discards the
/// generation: later evaluations return `ResetRequired`.
pub struct ReplSession {
    runtime: RefCell<Runtime>,
    planner: RefCell<TurnPlanner>,
    metadata: SessionMetadata,
    roots: HelperRoots,
    interrupt: V8Interrupt,
    reset_required: Option<Diagnostic>,
}

impl Runtime {
    /// Consumes a fresh, non-exited runtime into an interactive REPL session.
    ///
    /// Rejects an already-consumed or exited runtime, out-of-memory isolates,
    /// and calls made from inside an active Tokio runtime. Installs the private
    /// REPL realm helper before the first turn; the session owns the isolate
    /// until dropped.
    pub fn into_repl(mut self) -> Result<ReplSession, Error> {
        self.check_ready_for_single_shot()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        self.lifecycle = LifecycleState::SessionActive;
        let (roots, modules) = install_helper(&mut self)?;
        let isolate = self
            .js
            .as_mut()
            .expect("the isolate is present until Drop")
            .v8_isolate()
            .thread_safe_handle();
        let modules = modules
            .into_iter()
            .filter(|specifier| specifier.starts_with("vael:") || specifier.starts_with("node:"))
            .collect();
        Ok(ReplSession {
            runtime: RefCell::new(self),
            planner: RefCell::new(TurnPlanner::new(1)),
            metadata: SessionMetadata::new(1, modules, Palette::allowlisted()),
            roots,
            interrupt: V8Interrupt {
                cancelled: Arc::new(AtomicBool::new(false)),
                armed: Arc::new(AtomicBool::new(false)),
                notify: Arc::new(tokio::sync::Notify::new()),
                isolate,
            },
            reset_required: None,
        })
    }
}

impl ReplSession {
    /// Probes source and, when complete, produces a single-use plan.
    pub fn prepare(&self, source: &str, origin: Origin) -> Probe {
        self.planner.borrow_mut().prepare(source, origin)
    }

    /// Executes one prepared turn and commits its bindings only on success.
    pub fn evaluate(
        &mut self,
        prepared: PreparedTurn,
        options: TurnOptions,
    ) -> Result<TurnOutcome, Error> {
        if let Some(diag) = &self.reset_required {
            return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                diag.clone(),
            )));
        }
        {
            let runtime = self.runtime.borrow();
            if runtime.exit_state.borrow().exited {
                return Ok(TurnOutcome::new(TurnDisposition::Exited(
                    runtime.exit_state.borrow().exit_code.unwrap_or(0),
                )));
            }
        }
        if let Err(diag) = self.planner.borrow_mut().accept(&prepared) {
            return Ok(TurnOutcome::new(TurnDisposition::Invalid(diag)));
        }
        if prepared.module_path().exists() {
            return Ok(TurnOutcome::new(TurnDisposition::Invalid(
                Diagnostic::new(REPL_SESSION_LIMIT, "synthetic module path already exists")
                    .with_origin(prepared.origin().display_path.display().to_string()),
            )));
        }
        self.interrupt.arm();
        let result = self.run_turn(&prepared, &options);
        self.interrupt.disarm();
        self.interrupt.cancelled.store(false, Ordering::Release);
        match result {
            Ok((outcome, commit_bindings, clear_termination)) => {
                if clear_termination {
                    let mut runtime = self.runtime.borrow_mut();
                    if let Some(js) = runtime.js.as_mut() {
                        js.v8_isolate().cancel_terminate_execution();
                    }
                }
                if matches!(outcome.disposition, TurnDisposition::ResetRequired(_)) {
                    if let TurnDisposition::ResetRequired(diag) = &outcome.disposition {
                        self.mark_reset_required(diag.clone());
                    }
                    self.release_helper_roots();
                }
                if matches!(outcome.disposition, TurnDisposition::Interrupted) {
                    self.mark_reset_required(Diagnostic::new(
                        "REPL_INTERRUPTED",
                        "session was interrupted; create a new generation",
                    ));
                    self.release_helper_roots();
                }
                if commit_bindings && matches!(outcome.disposition, TurnDisposition::Value(_, _)) {
                    let commit_result = self
                        .planner
                        .borrow_mut()
                        .commit_bindings(prepared.new_bindings());
                    if let Err(diag) = commit_result {
                        self.mark_reset_required(diag.clone());
                        return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(diag)));
                    }
                }
                Ok(outcome)
            }
            Err(err) => {
                {
                    let mut runtime = self.runtime.borrow_mut();
                    if let Some(js) = runtime.js.as_mut() {
                        js.v8_isolate().cancel_terminate_execution();
                    }
                }
                self.mark_reset_required(Diagnostic::new(REPL_SESSION_LIMIT, err.to_string()));
                self.release_helper_roots();
                Err(err)
            }
        }
    }

    /// Returns getter-free completion candidates for a lexical query.
    pub fn complete(&self, query: &CompletionQuery) -> Result<Vec<String>, Error> {
        if self.reset_required.is_some() || !query.is_within_limits() {
            return Ok(Vec::new());
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            return Ok(Vec::new());
        }
        let Some(complete_fn) = self.roots.complete.clone() else {
            return Ok(Vec::new());
        };
        let (kind, root, segments) = match &query.kind {
            CompletionKind::Command => ("command", "", String::new()),
            CompletionKind::Module => ("module", "", String::new()),
            CompletionKind::Name => ("name", "", String::new()),
            CompletionKind::Property { root, segments } => {
                ("property", root.as_str(), segments.join("\u{0000}"))
            }
        };
        let prefix = query.prefix.as_str();
        let mut runtime = self.runtime.borrow_mut();
        let Runtime { js, ops, .. } = &mut *runtime;
        let js = js.as_mut().expect("the isolate is present until Drop");
        let ops = ops.as_ref().expect("the ops runtime is present until Drop");
        let args = {
            deno_core::scope!(scope, js);
            let mut args = Vec::with_capacity(4);
            for text in [kind, prefix, root, &segments] {
                let Some(string) = v8::String::new(scope, text) else {
                    return Ok(Vec::new());
                };
                let value: v8::Local<v8::Value> = string.into();
                args.push(v8::Global::new(scope, value));
            }
            args
        };
        let fut = js.call_with_args(&complete_fn, &args);
        let result = match ops.block_on(fut) {
            Ok(value) => value,
            Err(_) => return Ok(Vec::new()),
        };
        let values = {
            deno_core::scope!(scope, js);
            let local = v8::Local::new(scope, result);
            let Some(array) = v8::Local::<v8::Array>::try_from(local).ok() else {
                return Ok(Vec::new());
            };
            let mut raw = Vec::new();
            let length = array.length().min(128);
            for index in 0..length {
                let Some(item) = array.get_index(scope, index) else {
                    continue;
                };
                let Ok(text) = v8::Local::<v8::String>::try_from(item) else {
                    continue;
                };
                if text.length() > 1024 {
                    continue;
                }
                raw.push(text.to_rust_string_lossy(scope));
            }
            validate_completion_result(query, raw)
        };
        Ok(values)
    }

    /// Returns immutable session metadata.
    pub fn metadata(&self) -> &SessionMetadata {
        &self.metadata
    }

    /// Returns an interrupt handle for the active turn.
    pub fn interrupt_handle(&self) -> InterruptHandle {
        let state = self.interrupt.clone();
        InterruptHandle::new(move || state.interrupt())
    }

    /// Returns the explicit process exit code when one was selected.
    pub fn exit_code(&self) -> Option<i32> {
        self.runtime.borrow().exit_state.borrow().exit_code
    }

    fn mark_reset_required(&mut self, diagnostic: Diagnostic) {
        if self.reset_required.is_none() {
            self.reset_required = Some(diagnostic);
        }
    }

    fn release_helper_roots(&mut self) {
        self.roots.clear();
    }

    fn run_turn(
        &mut self,
        prepared: &PreparedTurn,
        options: &TurnOptions,
    ) -> Result<(TurnOutcome, bool, bool), Error> {
        let Some(invoke) = self.roots.invoke.clone() else {
            return Ok((
                TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new(REPL_SYNTAX, "REPL helper is not initialized")
                        .with_origin(prepared.origin().display_path.display().to_string()),
                )),
                false,
                false,
            ));
        };
        let Some(commit_success) = self.roots.commit_success.clone() else {
            return Ok((
                TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new(REPL_SYNTAX, "REPL helper is not initialized")
                        .with_origin(prepared.origin().display_path.display().to_string()),
                )),
                false,
                false,
            ));
        };
        let Some(commit_failure) = self.roots.commit_failure.clone() else {
            return Ok((
                TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new(REPL_SYNTAX, "REPL helper is not initialized")
                        .with_origin(prepared.origin().display_path.display().to_string()),
                )),
                false,
                false,
            ));
        };
        let roots = RootsSnapshot {
            invoke,
            commit_success,
            commit_failure,
        };
        let interrupt = self.interrupt.clone();
        let mut runtime = self.runtime.borrow_mut();
        let Runtime {
            js,
            ops,
            exit_state,
            oom_flag,
            redactions,
            ..
        } = &mut *runtime;
        let js = js.as_mut().expect("the isolate is present until Drop");
        let ops = ops.as_ref().expect("the ops runtime is present until Drop");
        let exit_state = std::rc::Rc::clone(exit_state);
        let oom_flag = Arc::clone(oom_flag);
        let redactions = redactions.clone();
        ops.block_on(async {
            execute_turn(
                js,
                prepared,
                options,
                &roots,
                &interrupt,
                &exit_state,
                &oom_flag,
                redactions.as_ref(),
            )
            .await
        })
    }
}

impl Drop for ReplSession {
    fn drop(&mut self) {
        self.interrupt.disarm();
        self.interrupt.cancelled.store(false, Ordering::Release);
        // Clear helper roots while the isolate is still alive so globals are
        // released on the owning thread before Runtime::drop tears down V8.
        self.roots.clear();
        if let Ok(mut runtime) = self.runtime.try_borrow_mut()
            && let Some(js) = runtime.js.as_mut()
        {
            js.v8_isolate().cancel_terminate_execution();
        }
    }
}

impl Session for ReplSession {
    type Error = Error;

    fn prepare(&self, source: &str, origin: Origin) -> Probe {
        ReplSession::prepare(self, source, origin)
    }

    fn evaluate(
        &mut self,
        prepared: PreparedTurn,
        options: TurnOptions,
    ) -> Result<TurnOutcome, Self::Error> {
        ReplSession::evaluate(self, prepared, options)
    }

    fn complete(&self, query: &CompletionQuery) -> Result<Vec<String>, Self::Error> {
        ReplSession::complete(self, query)
    }

    fn metadata(&self) -> &SessionMetadata {
        ReplSession::metadata(self)
    }

    fn interrupt_handle(&self) -> InterruptHandle {
        ReplSession::interrupt_handle(self)
    }

    fn exit_code(&self) -> Option<i32> {
        ReplSession::exit_code(self)
    }
}

trait IntoCoreError {
    fn into_core_error(self) -> CoreError;
}

impl IntoCoreError for CoreError {
    fn into_core_error(self) -> CoreError {
        self
    }
}

impl IntoCoreError for Box<deno_core::error::JsError> {
    fn into_core_error(self) -> CoreError {
        CoreErrorKind::Js(self).into_box()
    }
}

enum Drive<T> {
    Done(Result<T, CoreError>),
    Interrupted,
    Unsettled,
}

fn register_notify<'a>(
    cx: &mut TaskContext<'_>,
    slot: &mut Option<Pin<Box<tokio::sync::futures::Notified<'a>>>>,
    notify: &'a tokio::sync::Notify,
) {
    if slot.is_none() {
        *slot = Some(Box::pin(notify.notified()));
    }
    if slot
        .as_mut()
        .is_some_and(|notified| notified.as_mut().poll(cx).is_ready())
    {
        *slot = None;
        cx.waker().wake_by_ref();
    }
}

async fn drive_load_future<F, T, E>(fut: F, interrupt: &V8Interrupt) -> Drive<T>
where
    F: Future<Output = Result<T, E>>,
    E: IntoCoreError,
{
    let mut fut = Box::pin(fut);
    let mut notified: Option<Pin<Box<tokio::sync::futures::Notified<'_>>>> = None;
    std::future::poll_fn(|cx| {
        if interrupt.cancelled.load(Ordering::Acquire) {
            return Poll::Ready(Drive::Interrupted);
        }
        if let Poll::Ready(result) = fut.as_mut().poll(cx) {
            return Poll::Ready(Drive::Done(result.map_err(IntoCoreError::into_core_error)));
        }
        register_notify(cx, &mut notified, &interrupt.notify);
        Poll::Pending
    })
    .await
}

async fn drive_future<F, T, E>(
    js: &mut JsRuntime,
    fut: F,
    interrupt: &V8Interrupt,
    interactive_idle: bool,
) -> Drive<T>
where
    F: Future<Output = Result<T, E>>,
    E: IntoCoreError,
{
    let mut fut = Box::pin(fut);
    let mut notified: Option<Pin<Box<tokio::sync::futures::Notified<'_>>>> = None;
    std::future::poll_fn(|cx| {
        if interrupt.cancelled.load(Ordering::Acquire) {
            return Poll::Ready(Drive::Interrupted);
        }
        if let Poll::Ready(result) = fut.as_mut().poll(cx) {
            return Poll::Ready(Drive::Done(result.map_err(IntoCoreError::into_core_error)));
        }
        match js.poll_event_loop(cx, PollEventLoopOptions::default()) {
            Poll::Ready(Ok(())) => {
                if interrupt.cancelled.load(Ordering::Acquire) {
                    return Poll::Ready(Drive::Interrupted);
                }
                if let Poll::Ready(result) = fut.as_mut().poll(cx) {
                    return Poll::Ready(Drive::Done(
                        result.map_err(IntoCoreError::into_core_error),
                    ));
                }
                if interrupt.cancelled.load(Ordering::Acquire) {
                    return Poll::Ready(Drive::Interrupted);
                }
                if interactive_idle {
                    register_notify(cx, &mut notified, &interrupt.notify);
                    Poll::Pending
                } else {
                    Poll::Ready(Drive::Unsettled)
                }
            }
            Poll::Ready(Err(error)) => {
                if interrupt.cancelled.load(Ordering::Acquire) {
                    return Poll::Ready(Drive::Interrupted);
                }
                Poll::Ready(Drive::Done(Err(error)))
            }
            Poll::Pending => {
                register_notify(cx, &mut notified, &interrupt.notify);
                Poll::Pending
            }
        }
    })
    .await
}

enum DrainOutcome {
    Idle,
    Interrupted,
    Detached(CoreError),
}

async fn trailing_drain(js: &mut JsRuntime, interrupt: &V8Interrupt) -> DrainOutcome {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(25);
    let mut notified: Option<Pin<Box<tokio::sync::futures::Notified<'_>>>> = None;
    let drain = std::future::poll_fn(|cx| {
        if interrupt.cancelled.load(Ordering::Acquire) {
            return Poll::Ready(DrainOutcome::Interrupted);
        }
        match js.poll_event_loop(cx, PollEventLoopOptions::default()) {
            Poll::Ready(Ok(())) => Poll::Ready(DrainOutcome::Idle),
            Poll::Ready(Err(error)) => {
                if interrupt.cancelled.load(Ordering::Acquire) {
                    Poll::Ready(DrainOutcome::Interrupted)
                } else {
                    Poll::Ready(DrainOutcome::Detached(error))
                }
            }
            Poll::Pending => {
                register_notify(cx, &mut notified, &interrupt.notify);
                Poll::Pending
            }
        }
    });
    match tokio::time::timeout_at(deadline, drain).await {
        Ok(outcome) => outcome,
        Err(_) => DrainOutcome::Idle,
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_turn(
    js: &mut JsRuntime,
    prepared: &PreparedTurn,
    options: &TurnOptions,
    roots: &RootsSnapshot,
    interrupt: &V8Interrupt,
    exit_state: &std::rc::Rc<RefCell<ProcessExitState>>,
    oom_flag: &Arc<AtomicBool>,
    redactions: Option<&vaeljs_remote::Redactions>,
) -> Result<(TurnOutcome, bool, bool), Error> {
    let origin_display = prepared.origin().display_path.display().to_string();
    let reset = |message: String| -> (TurnOutcome, bool, bool) {
        (
            TurnOutcome::new(TurnDisposition::ResetRequired(
                Diagnostic::new(REPL_SESSION_LIMIT, message).with_origin(origin_display.clone()),
            )),
            false,
            false,
        )
    };
    let interrupted = || -> (TurnOutcome, bool, bool) {
        (TurnOutcome::new(TurnDisposition::Interrupted), false, true)
    };
    if oom_flag.load(Ordering::Acquire) {
        return Err(Error::MemoryLimitExceeded);
    }

    let module_url = prepared.module_url().clone();
    let generated = prepared.generated_source().to_string();
    let load_fut = js.load_side_es_module_from_code(&module_url, generated);
    let module_id = match drive_load_future(load_fut, interrupt).await {
        Drive::Done(Ok(module_id)) => module_id,
        Drive::Done(Err(error)) => return Ok(reset(redacted_text(&error.to_string(), redactions))),
        Drive::Interrupted => return Ok(interrupted()),
        Drive::Unsettled => return Ok(reset("module load did not settle".to_string())),
    };

    let eval_fut = js.mod_evaluate(module_id);
    match drive_future(js, eval_fut, interrupt, false).await {
        Drive::Done(Ok(())) => {}
        Drive::Done(Err(error)) => {
            if interrupt.cancelled.load(Ordering::Acquire) {
                return Ok(interrupted());
            }
            return Ok(reset(redacted_text(&error.to_string(), redactions)));
        }
        Drive::Interrupted => return Ok(interrupted()),
        Drive::Unsettled => return Ok(reset("module evaluation did not settle".to_string())),
    }
    if exit_state.borrow().exited {
        return Ok((
            TurnOutcome::new(TurnDisposition::Exited(
                exit_state.borrow().exit_code.unwrap_or(0),
            )),
            false,
            false,
        ));
    }

    let factory_global = {
        let ns_res = js.get_module_namespace(module_id);
        let namespace = match ns_res {
            Ok(namespace) => namespace,
            Err(error) => return Ok(reset(redacted_text(&error.to_string(), redactions))),
        };
        deno_core::scope!(scope, js);
        let ns = v8::Local::new(scope, namespace);
        let Some(key) = v8::String::new(scope, "default") else {
            return Ok(reset("cannot allocate factory export key".to_string()));
        };
        let Some(value) = ns.get(scope, key.into()) else {
            return Ok(reset("turn module default export is missing".to_string()));
        };
        let Ok(function) = v8::Local::<v8::Function>::try_from(value) else {
            return Ok(reset(
                "turn module default export is not a function".to_string(),
            ));
        };
        let function = v8::Global::new(scope, function);
        let local = v8::Local::new(scope, &function);
        let local: v8::Local<v8::Value> = local.into();
        (function, v8::Global::new(scope, local))
    };
    let _factory_only = factory_global.0;
    let factory_value = factory_global.1;

    let invoke_args = [factory_value];
    let call_fut = js.call_with_args(&roots.invoke, &invoke_args);
    let boxed = match drive_future(js, call_fut, interrupt, options.interactive).await {
        Drive::Done(Ok(value)) => value,
        Drive::Done(Err(error)) => {
            if interrupt.cancelled.load(Ordering::Acquire) {
                return Ok(interrupted());
            }
            if exit_state.borrow().exited {
                return Ok((
                    TurnOutcome::new(TurnDisposition::Exited(
                        exit_state.borrow().exit_code.unwrap_or(0),
                    )),
                    false,
                    false,
                ));
            }
            return Ok(reset(redacted_text(&error.to_string(), redactions)));
        }
        Drive::Interrupted => return Ok(interrupted()),
        Drive::Unsettled => {
            return Ok((
                TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new("REPL_UNSETTLED", UNSETTLED_ROOT)
                        .with_origin(origin_display.clone()),
                )),
                false,
                false,
            ));
        }
    };
    if exit_state.borrow().exited {
        return Ok((
            TurnOutcome::new(TurnDisposition::Exited(
                exit_state.borrow().exit_code.unwrap_or(0),
            )),
            false,
            false,
        ));
    }

    let mut detached = Vec::new();
    match trailing_drain(js, interrupt).await {
        DrainOutcome::Idle => {}
        DrainOutcome::Interrupted => return Ok(interrupted()),
        DrainOutcome::Detached(error) => {
            detached.push(
                Diagnostic::new(REPL_ERROR, redacted_text(&error.to_string(), redactions))
                    .with_origin(origin_display.clone()),
            );
        }
    }
    if interrupt.cancelled.load(Ordering::Acquire) {
        return Ok(interrupted());
    }
    if exit_state.borrow().exited {
        return Ok((
            TurnOutcome::new(TurnDisposition::Exited(
                exit_state.borrow().exit_code.unwrap_or(0),
            )),
            false,
            false,
        ));
    }
    if oom_flag.load(Ordering::Acquire) {
        return Err(Error::MemoryLimitExceeded);
    }

    let expected_names: Vec<String> = prepared
        .new_bindings()
        .iter()
        .map(|binding| binding.name.clone())
        .collect();
    let committed = commit_turn(js, roots, boxed, &expected_names, options).await;
    let committed = match committed {
        Ok(record) => record,
        Err(error) => {
            if interrupt.cancelled.load(Ordering::Acquire) {
                return Ok(interrupted());
            }
            return Ok(reset(redacted_text(&error, redactions)));
        }
    };
    let outcome = match committed.kind.as_str() {
        "value" => {
            let style = match committed.role.as_str() {
                "green" => StyleRole::Green,
                "yellow" => StyleRole::Yellow,
                "magenta" => StyleRole::Magenta,
                "gray" => StyleRole::Gray,
                _ => StyleRole::Plain,
            };
            TurnOutcome {
                disposition: TurnDisposition::Value(committed.text, style),
                diagnostics: detached,
            }
        }
        "thrown" => TurnOutcome {
            disposition: TurnDisposition::Thrown(
                Diagnostic::new(REPL_ERROR, committed.message.unwrap_or(committed.text))
                    .with_origin(origin_display),
            ),
            diagnostics: detached,
        },
        _ => {
            return Ok(reset("unknown REPL commit result".to_string()));
        }
    };
    let commit_bindings = matches!(outcome.disposition, TurnDisposition::Value(_, _));
    Ok((outcome, commit_bindings, false))
}

struct CommitResult {
    kind: String,
    text: String,
    role: String,
    message: Option<String>,
}

async fn commit_turn(
    js: &mut JsRuntime,
    roots: &RootsSnapshot,
    boxed: v8::Global<v8::Value>,
    expected_names: &[String],
    options: &TurnOptions,
) -> Result<CommitResult, String> {
    let (is_success, args) = {
        deno_core::scope!(scope, js);
        let box_local = v8::Local::new(scope, boxed.clone());
        let Some(box_object) = v8::Local::<v8::Object>::try_from(box_local).ok() else {
            return Err("internal: boxed REPL result is not an object".to_string());
        };
        let Some(key) = v8::String::new(scope, "_vael_repl_box_kind") else {
            return Err("internal: boxed REPL result key allocation failed".to_string());
        };
        let Some(value) = box_object.get(scope, key.into()) else {
            return Err("internal: boxed REPL result has no kind".to_string());
        };
        let kind = value.to_rust_string_lossy(scope);
        let is_success = if kind == "_vael_repl_box_ok" {
            true
        } else if kind == "_vael_repl_box_fail" {
            false
        } else {
            return Err("internal: boxed REPL result has an unknown kind".to_string());
        };
        let mut args = Vec::new();
        args.push(boxed.clone());
        if is_success {
            let Some(array) = Some(v8::Array::new(scope, expected_names.len() as i32)) else {
                return Err("internal: expected names array allocation failed".to_string());
            };
            let null_proto = v8::null(scope).into();
            if array.set_prototype(scope, null_proto) != Some(true) {
                return Err("internal: expected names prototype setup failed".to_string());
            }
            for (index, name) in expected_names.iter().enumerate() {
                let Some(string) = v8::String::new(scope, name) else {
                    return Err("internal: expected name allocation failed".to_string());
                };
                if array.set_index(scope, index as u32, string.into()) != Some(true) {
                    return Err("internal: expected name assignment failed".to_string());
                }
            }
            let array_value: v8::Local<v8::Value> = array.into();
            args.push(v8::Global::new(scope, array_value));
        }
        let columns = v8::Number::new(scope, options.columns as f64);
        let columns_value: v8::Local<v8::Value> = columns.into();
        args.push(v8::Global::new(scope, columns_value));
        let interactive = v8::Boolean::new(scope, options.interactive);
        let interactive_value: v8::Local<v8::Value> = interactive.into();
        args.push(v8::Global::new(scope, interactive_value));
        (is_success, args)
    };
    let function = if is_success {
        &roots.commit_success
    } else {
        &roots.commit_failure
    };
    let fut = js.call_with_args(function, &args);
    let record = fut.await.map_err(|error| error.to_string())?;
    let record = {
        deno_core::scope!(scope, js);
        let local = v8::Local::new(scope, record);
        let Some(object) = v8::Local::<v8::Object>::try_from(local).ok() else {
            return Err("internal: REPL commit result is not an object".to_string());
        };
        let read = |scope: &v8::PinScope<'_, '_>, name: &str| -> Option<String> {
            let key = v8::String::new(scope, name)?;
            let value = object.get(scope, key.into())?;
            let text = v8::Local::<v8::String>::try_from(value).ok()?;
            if text.length() > 256 * 1024 {
                return None;
            }
            Some(text.to_rust_string_lossy(scope))
        };
        let kind = read(scope, "kind")
            .ok_or_else(|| "internal: REPL commit result has no kind".to_string())?;
        let text = read(scope, "text").unwrap_or_default();
        let role = read(scope, "role").unwrap_or_default();
        let message = read(scope, "message");
        CommitResult {
            kind,
            text,
            role,
            message,
        }
    };
    Ok(record)
}

fn redacted_text(text: &str, redactions: Option<&vaeljs_remote::Redactions>) -> String {
    match redactions {
        Some(redactions) => crate::remote_redact::redact_known_text(text, redactions),
        None => text.to_string(),
    }
}

fn install_helper(runtime: &mut Runtime) -> Result<(HelperRoots, Vec<String>), Error> {
    let js = runtime
        .js
        .as_mut()
        .expect("the isolate is present until Drop");
    let fmt_global = js
        .execute_script(
            "<vael:repl-fmt>",
            format!("{}()", vaeljs_builtins::fmt::INSTALLER_SOURCE),
        )
        .map_err(|error| Error::Core(CoreErrorKind::Js(error).into_box()))?;
    let ansi_global = js
        .execute_script(
            "<vael:repl-ansi>",
            format!("{}()", vaeljs_builtins::ansi::INSTALLER_SOURCE),
        )
        .map_err(|error| Error::Core(CoreErrorKind::Js(error).into_box()))?;
    let modules_global = js
        .execute_script("<vael:repl-modules>", "Vael.getBuiltInModulesList()")
        .map_err(|error| Error::Core(CoreErrorKind::Js(error).into_box()))?;
    let installer_global = js
        .execute_script(
            "<vael:repl-installer>",
            format!("({})", vaeljs_builtins::repl::INSTALLER_SOURCE),
        )
        .map_err(|error| Error::Core(CoreErrorKind::Js(error).into_box()))?;

    let (roots, modules) = {
        deno_core::scope!(scope, js);
        let fmt_bundle_local = v8::Local::new(scope, fmt_global);
        let Ok(fmt_bundle_object) = v8::Local::<v8::Object>::try_from(fmt_bundle_local)
            .ok()
            .ok_or(())
        else {
            return Err(Error::NativeBuiltins(
                "private fmt bundle is not an object".to_string(),
            ));
        };
        let Some(fmt_key) = v8::String::new(scope, vaeljs_builtins::fmt::SPECIFIER) else {
            return Err(Error::NativeBuiltins(
                "cannot allocate fmt specifier key".to_string(),
            ));
        };
        let Some(fmt_local) = fmt_bundle_object.get(scope, fmt_key.into()) else {
            return Err(Error::NativeBuiltins(
                "private fmt module is missing".to_string(),
            ));
        };
        let ansi_local = v8::Local::new(scope, ansi_global);
        let modules_local = v8::Local::new(scope, modules_global);
        let Some(modules_array) = v8::Local::<v8::Array>::try_from(modules_local).ok() else {
            return Err(Error::NativeBuiltins(
                "Vael.getBuiltInModulesList() did not return an array".to_string(),
            ));
        };
        let mut modules = Vec::new();
        let length = modules_array.length();
        for index in 0..length {
            let Some(item) = modules_array.get_index(scope, index) else {
                continue;
            };
            if item.is_string() {
                modules.push(item.to_rust_string_lossy(scope));
            }
        }

        let installer_local = v8::Local::new(scope, installer_global);
        let Ok(installer) = v8::Local::<v8::Function>::try_from(installer_local) else {
            return Err(Error::NativeBuiltins(
                "REPL installer did not evaluate to a function".to_string(),
            ));
        };

        let host = v8::Object::new(scope);
        set_property(scope, &host, "fmt", fmt_local)?;
        set_property(scope, &host, "ansi", ansi_local)?;
        let global = scope.get_current_context().global(scope);
        set_property(scope, &host, "global", global.into())?;
        let module_array = v8::Array::new(scope, modules.len() as i32);
        for (index, specifier) in modules.iter().enumerate() {
            let Some(string) = v8::String::new(scope, specifier) else {
                return Err(Error::NativeBuiltins(
                    "module specifier allocation failed".to_string(),
                ));
            };
            module_array.set_index(scope, index as u32, string.into());
        }
        set_property(scope, &host, "modules", module_array.into())?;
        let is_proxy = v8::Function::new(scope, repl_is_proxy)
            .ok_or_else(|| Error::NativeBuiltins("isProxy allocation failed".to_string()))?;
        set_property(scope, &host, "isProxy", is_proxy.into())?;
        let is_promise = v8::Function::new(scope, repl_is_promise)
            .ok_or_else(|| Error::NativeBuiltins("isPromise allocation failed".to_string()))?;
        set_property(scope, &host, "isPromise", is_promise.into())?;
        let is_error = v8::Function::new(scope, repl_is_error)
            .ok_or_else(|| Error::NativeBuiltins("isError allocation failed".to_string()))?;
        set_property(scope, &host, "isError", is_error.into())?;
        let is_module_namespace =
            v8::Function::new(scope, repl_is_module_namespace).ok_or_else(|| {
                Error::NativeBuiltins("isModuleNamespace allocation failed".to_string())
            })?;
        set_property(
            scope,
            &host,
            "isModuleNamespace",
            is_module_namespace.into(),
        )?;
        let get_env = v8::Function::new(scope, repl_get_env)
            .ok_or_else(|| Error::NativeBuiltins("getEnv allocation failed".to_string()))?;
        set_property(scope, &host, "getEnv", get_env.into())?;

        let recv = v8::undefined(scope).into();
        let Some(helper_value) = installer.call(scope, recv, &[host.into()]) else {
            return Err(Error::NativeBuiltins("REPL installer failed".to_string()));
        };
        let Ok(helper) = v8::Local::<v8::Object>::try_from(helper_value) else {
            return Err(Error::NativeBuiltins(
                "REPL installer did not return an object".to_string(),
            ));
        };
        let read_method =
            |scope: &v8::PinScope<'_, '_>, name: &str| -> Result<v8::Global<v8::Function>, Error> {
                let key = v8::String::new(scope, name).ok_or_else(|| {
                    Error::NativeBuiltins("REPL method key allocation failed".to_string())
                })?;
                let value = helper.get(scope, key.into()).ok_or_else(|| {
                    Error::NativeBuiltins(format!("REPL helper method `{name}` is missing"))
                })?;
                let function = v8::Local::<v8::Function>::try_from(value).map_err(|_| {
                    Error::NativeBuiltins(format!("REPL helper method `{name}` is not a function"))
                })?;
                Ok(v8::Global::new(scope, function))
            };
        let roots = HelperRoots {
            helper: Some(v8::Global::new(scope, helper)),
            invoke: Some(read_method(scope, "invoke")?),
            commit_success: Some(read_method(scope, "commitSuccess")?),
            commit_failure: Some(read_method(scope, "commitFailure")?),
            complete: Some(read_method(scope, "complete")?),
        };
        Ok::<_, Error>((roots, modules))
    }?;
    Ok((roots, modules))
}

fn set_property<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: &v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) -> Result<(), Error> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(Error::NativeBuiltins(format!(
            "cannot allocate host property `{name}`"
        )));
    };
    if object.set(scope, key.into(), value) != Some(true) {
        return Err(Error::NativeBuiltins(format!(
            "cannot set host property `{name}`"
        )));
    }
    Ok(())
}

fn repl_is_proxy<'s>(
    _scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    rv.set_bool(args.get(0).is_proxy());
}

fn repl_is_promise<'s>(
    _scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    rv.set_bool(args.get(0).is_promise());
}

fn repl_is_error<'s>(
    _scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    rv.set_bool(args.get(0).is_native_error());
}

fn repl_is_module_namespace<'s>(
    _scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    rv.set_bool(args.get(0).is_module_namespace_object());
}

fn repl_get_env<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let value = args.get(0);
    if !value.is_string() {
        rv.set_undefined();
        return;
    }
    let name = value.to_rust_string_lossy(scope);
    if !matches!(name.as_str(), "NO_COLOR" | "TERM" | "FORCE_COLOR") {
        rv.set_undefined();
        return;
    }
    match std::env::var(&name) {
        Ok(value) => {
            if let Some(string) = v8::String::new(scope, &value) {
                rv.set(string.into());
            } else {
                rv.set_undefined();
            }
        }
        Err(_) => rv.set_undefined(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use vaeljs_module_policy::repl::{JoinMode, SyntaxMode, parse_completion_context};

    fn origin(base: &Path) -> Origin {
        Origin::new(base.join("turn.vts"), SyntaxMode::TypeScript, base)
    }

    fn eval(session: &mut ReplSession, base: &Path, source: &str) -> TurnOutcome {
        let prepared = match session.prepare(source, origin(base)) {
            Probe::Ready(turn) => turn,
            other => panic!("expected Ready for {source:?}, got {other:?}"),
        };
        session
            .evaluate(
                prepared,
                TurnOptions {
                    interactive: true,
                    columns: 80,
                },
            )
            .expect("evaluation infrastructure")
    }

    fn value_text(session: &mut ReplSession, base: &Path, source: &str) -> String {
        match eval(session, base, source).disposition {
            TurnDisposition::Value(text, _) => text,
            other => panic!("expected value for {source:?}, got {other:?}"),
        }
    }

    fn assert_thrown(outcome: TurnOutcome) -> String {
        match outcome.disposition {
            TurnDisposition::Thrown(diag) => diag.message,
            other => panic!("expected thrown, got {other:?}"),
        }
    }

    #[test]
    fn live_closures_const_errors_destructuring_and_slots() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut session = Runtime::new().unwrap().into_repl().unwrap();

        assert_eq!(
            value_text(
                &mut session,
                base,
                "const x: number = await Promise.resolve(42)"
            ),
            "undefined"
        );
        assert_eq!(value_text(&mut session, base, "x + 1"), "43");
        assert_eq!(
            value_text(&mut session, base, "const { a: answer } = { a: _ }"),
            "undefined"
        );
        assert_eq!(value_text(&mut session, base, "answer"), "43");

        assert_eq!(
            value_text(
                &mut session,
                base,
                "let count = 0; function inc() { return ++count }"
            ),
            "undefined"
        );
        assert_eq!(value_text(&mut session, base, "count = 4"), "4");
        assert_eq!(value_text(&mut session, base, "inc()"), "5");
        assert_eq!(value_text(&mut session, base, "const c = 1; c"), "1");
        let err = assert_thrown(eval(&mut session, base, "c = 2"));
        assert!(
            err.to_lowercase().contains("setter")
                || err.to_lowercase().contains("read-only")
                || err.to_lowercase().contains("read only")
                || err.to_lowercase().contains("const")
                || err.to_lowercase().contains("assign")
                || err.to_lowercase().contains("getter"),
            "{err}"
        );
        assert_eq!(value_text(&mut session, base, "c"), "1");
        assert_eq!(
            value_text(
                &mut session,
                base,
                "const { a, b = 2, ...rest } = { a: 1, b: 3, c: 4 }; a + b"
            ),
            "4"
        );
        assert_eq!(value_text(&mut session, base, "rest.c"), "4");
        assert_eq!(
            value_text(&mut session, base, "{ var visible = 9; let hidden = 1; }"),
            "undefined"
        );
        assert_eq!(value_text(&mut session, base, "visible"), "9");
        assert!(matches!(
            eval(&mut session, base, "hidden").disposition,
            TurnDisposition::Thrown(_)
        ));
        assert_eq!(
            value_text(&mut session, base, "const sentinel = { tag: 1 }"),
            "undefined"
        );
        assert_eq!(
            value_text(&mut session, base, "let counter2 = 0"),
            "undefined"
        );
        assert_thrown(eval(
            &mut session,
            base,
            "const ghost = 1; counter2++; throw sentinel",
        ));
        assert_eq!(value_text(&mut session, base, "counter2"), "1");
        assert_eq!(
            value_text(&mut session, base, "typeof ghost"),
            "'undefined'"
        );
        assert_eq!(
            value_text(&mut session, base, "_error === sentinel"),
            "true"
        );
        assert_eq!(value_text(&mut session, base, "1 + 1"), "2");
        assert_eq!(value_text(&mut session, base, "_"), "2");
        assert_eq!(
            value_text(&mut session, base, "_error === sentinel"),
            "true"
        );
        assert_eq!(value_text(&mut session, base, "_"), "true");
        assert_eq!(value_text(&mut session, base, "_ = 10"), "10");
        assert_eq!(value_text(&mut session, base, "3 + 4"), "7");
        assert_eq!(value_text(&mut session, base, "_"), "10");
        assert_thrown(eval(
            &mut session,
            base,
            "await Promise.reject(new Error(\"oops\"))",
        ));
        assert_eq!(value_text(&mut session, base, "_error.message"), "'oops'");
    }

    #[test]
    fn imports_and_event_loop_on_v8() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        std::fs::write(
            base.join("fixture.vts"),
            "export let counter = 0; export function bump() { return ++counter } export default 10;\n",
        )
        .unwrap();
        std::fs::write(base.join("data.json"), "{\"v\":7}\n").unwrap();
        let mut session = Runtime::new().unwrap().into_repl().unwrap();

        assert_eq!(
            value_text(
                &mut session,
                base,
                "import { bump, counter } from \"./fixture.vts\""
            ),
            "undefined"
        );
        assert_eq!(value_text(&mut session, base, "bump()"), "1");
        assert_eq!(value_text(&mut session, base, "counter"), "1");
        assert_eq!(
            value_text(
                &mut session,
                base,
                "import * as fixture from \"./fixture.vts\"; fixture.counter"
            ),
            "1"
        );
        assert_eq!(
            value_text(
                &mut session,
                base,
                "import * as fs from \"vael:fs\"; typeof fs.readFileSync"
            ),
            "'function'"
        );
        assert_eq!(
            value_text(&mut session, base, "fs === await import(\"vael:fs\")"),
            "true"
        );
        #[cfg(feature = "node-compat")]
        assert_eq!(
            value_text(
                &mut session,
                base,
                "import { join } from \"node:path\"; join(\"a\", \"b\")"
            ),
            if cfg!(windows) { "'a\\\\b'" } else { "'a/b'" }
        );
        assert_eq!(
            value_text(
                &mut session,
                base,
                "typeof (await import(\"vael:fs\")).readFileSync"
            ),
            "'function'"
        );
        assert_eq!(
            value_text(
                &mut session,
                base,
                "import data from \"./data.json\" with { type: \"json\" }; data.v"
            ),
            "7"
        );
        assert_eq!(
            value_text(
                &mut session,
                base,
                "import type { Nope } from \"./missing.ts\"; 1"
            ),
            "1"
        );
        let missing = assert_thrown(eval(
            &mut session,
            base,
            "import { nope } from \"./fixture.vts\"",
        ));
        assert!(missing.contains("nope"), "{missing}");
        assert!(matches!(
            session.prepare("const counter = 1", origin(base)),
            Probe::Invalid(_)
        ));
        #[cfg(feature = "node-compat")]
        {
            let timer = value_text(
                &mut session,
                base,
                "await new Promise((resolve) => setTimeout(() => resolve(7), 20))",
            );
            assert_eq!(timer, "7");
        }
    }

    #[test]
    fn completion_does_not_invoke_getters_or_proxy_traps() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut session = Runtime::new().unwrap().into_repl().unwrap();

        let _ = value_text(
            &mut session,
            base,
            "globalThis.__getterCount = 0; const obj = {}; Object.defineProperty(obj, \"visible\", { value: 1, enumerable: true }); Object.defineProperty(obj, \"secret\", { get() { globalThis.__getterCount++; return 2; }, enumerable: true });",
        );
        let names = session
            .complete(&parse_completion_context("obj.", 4).unwrap())
            .unwrap();
        assert!(names.contains(&"visible".to_string()), "{names:?}");
        assert!(names.contains(&"secret".to_string()), "{names:?}");
        assert_eq!(
            value_text(&mut session, base, "globalThis.__getterCount"),
            "0"
        );

        let _ = value_text(
            &mut session,
            base,
            "const proto = { x: { deep: 1 } }; const child = Object.create(proto); Object.defineProperty(child, \"x\", { get() { globalThis.__getterCount++; return { other: 2 }; } });",
        );
        assert!(
            session
                .complete(&parse_completion_context("child.x.", 8).unwrap())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            value_text(&mut session, base, "globalThis.__getterCount"),
            "0"
        );

        let _ = value_text(
            &mut session,
            base,
            "globalThis.__trapCount = 0; const handler = new Proxy({}, { get(t, k) { globalThis.__trapCount++; return undefined; }, ownKeys(t) { globalThis.__trapCount++; return [\"a\"]; }, getOwnPropertyDescriptor(t, k) { globalThis.__trapCount++; return { value: 1, configurable: true, enumerable: true }; }, getPrototypeOf(t) { globalThis.__trapCount++; return null; }, has(t, k) { globalThis.__trapCount++; return false; } }); const prox = new Proxy({ a: 1, b: 2 }, handler);",
        );
        assert!(
            session
                .complete(&parse_completion_context("prox.", 5).unwrap())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            value_text(&mut session, base, "globalThis.__trapCount"),
            "0"
        );

        assert_eq!(
            session
                .complete(&parse_completion_context(".he", 3).unwrap())
                .unwrap(),
            vec!["help".to_string()]
        );
        let module = session
            .complete(&parse_completion_context("import(\"vael:f", 14).unwrap())
            .unwrap();
        assert!(module.iter().any(|name| name == "vael:fs"), "{module:?}");
        #[cfg(feature = "vael-fmt")]
        assert!(module.iter().any(|name| name == "vael:fmt"), "{module:?}");
        let name = session
            .complete(&parse_completion_context("conso", 5).unwrap())
            .unwrap();
        assert!(name.iter().any(|n| n == "console"), "{name:?}");
    }

    #[test]
    fn completion_formatting_bounds_and_poisoned_prototypes() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut session = Runtime::new().unwrap().into_repl().unwrap();
        let _ = value_text(
            &mut session,
            base,
            "globalThis.__arrayHits = 0; Object.defineProperty(Array.prototype, \"0\", { set(v) { globalThis.__arrayHits++; }, configurable: true });",
        );
        let _ = value_text(
            &mut session,
            base,
            "globalThis.__arrayHits = 0; const plain = { visible: 1, hidden: 2 };",
        );
        let names = session
            .complete(&parse_completion_context("plain.", 6).unwrap())
            .unwrap();
        assert!(names.contains(&"visible".to_string()), "{names:?}");
        assert_eq!(
            value_text(&mut session, base, "globalThis.__arrayHits"),
            "0"
        );
        assert_eq!(
            session
                .complete(&parse_completion_context(".he", 3).unwrap())
                .unwrap(),
            vec!["help".to_string()]
        );
        assert_eq!(
            value_text(&mut session, base, "globalThis.__arrayHits"),
            "0"
        );

        let _ = value_text(
            &mut session,
            base,
            "globalThis.__trapHits = 0; const handler = { ownKeys(t) { globalThis.__trapHits++; return Reflect.ownKeys(t); }, get(t, k) { globalThis.__trapHits++; return Reflect.get(t, k); }, getOwnPropertyDescriptor(t, k) { globalThis.__trapHits++; return Reflect.getOwnPropertyDescriptor(t, k); }, getPrototypeOf(t) { globalThis.__trapHits++; return null; }, has(t, k) { globalThis.__trapHits++; return false; } };",
        );
        let _ = value_text(&mut session, base, "globalThis.__trapHits = 0;");
        assert_eq!(
            value_text(&mut session, base, "new Proxy({ x: 1 }, handler)"),
            "[Proxy]"
        );
        assert_eq!(
            value_text(&mut session, base, "new Proxy(function () {}, handler)"),
            "[Proxy]"
        );
        let _ = value_text(
            &mut session,
            base,
            "const revoked = Proxy.revocable({ y: 2 }, handler); revoked.revoke();",
        );
        assert_eq!(value_text(&mut session, base, "revoked.proxy"), "[Proxy]");
        assert_eq!(value_text(&mut session, base, "globalThis.__trapHits"), "0");

        let _ = value_text(
            &mut session,
            base,
            "globalThis.__formatHits = 0; const custom = { visible: 1, get secret() { globalThis.__formatHits++; return 2; } }; custom[Symbol.for(\"nodejs.util.inspect.custom\")] = () => { globalThis.__formatHits++; return \"CUSTOM\"; }; custom.toString = () => { globalThis.__formatHits++; return \"TOSTRING\"; };",
        );
        let custom = value_text(&mut session, base, "custom");
        assert!(custom.contains("visible"), "{custom}");
        assert!(!custom.contains("CUSTOM"), "{custom}");
        assert!(!custom.contains("TOSTRING"), "{custom}");
        assert_eq!(
            value_text(&mut session, base, "globalThis.__formatHits"),
            "0"
        );

        let big = value_text(
            &mut session,
            base,
            "const big = {}; for (let i = 0; i < 300; i++) big[\"k\" + i] = i; big",
        );
        assert!(big.len() <= 64 * 1024, "len={}", big.len());

        let huge_query = CompletionQuery {
            range: vaeljs_module_policy::repl::CompletionRange { start: 0, end: 0 },
            prefix: "x".repeat(1024),
            kind: CompletionKind::Name,
        };
        assert!(session.complete(&huge_query).unwrap().is_empty());
    }

    #[test]
    fn poisoned_descriptors_split_huge_indexed_and_bigint_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut session = Runtime::new().unwrap().into_repl().unwrap();
        let _ = value_text(
            &mut session,
            base,
            "globalThis.__hits = 0; Object.defineProperty(Object.prototype, \"get\", { get() { globalThis.__hits++; }, configurable: true }); Object.defineProperty(Object.prototype, \"set\", { get() { globalThis.__hits++; }, configurable: true }); String.prototype[Symbol.split] = function () { globalThis.__hits++; return []; };",
        );
        let _ = value_text(
            &mut session,
            base,
            "const nested = { child: { alpha: 1 } };",
        );
        let names = session
            .complete(&parse_completion_context("nested.child.al", 15).unwrap())
            .unwrap();
        assert!(names.contains(&"alpha".to_string()), "{names:?}");
        let commands = session
            .complete(&parse_completion_context(".he", 3).unwrap())
            .unwrap();
        assert_eq!(commands, vec!["help".to_string()]);
        let rendered = value_text(&mut session, base, "nested");
        assert!(rendered.contains("child"), "{rendered}");
        assert_eq!(value_text(&mut session, base, "globalThis.__hits"), "0");

        let _ = value_text(
            &mut session,
            base,
            "const huge = new Uint8Array(1_000_000);",
        );
        let started = std::time::Instant::now();
        let methods = session
            .complete(&parse_completion_context("huge.set", 8).unwrap())
            .unwrap();
        assert!(methods.iter().any(|name| name == "set"), "{methods:?}");
        let typed = value_text(&mut session, base, "huge");
        assert!(typed.len() < 64 * 1024, "len={}", typed.len());
        assert!(typed.contains("Uint8Array"), "{typed}");
        assert_eq!(
            value_text(&mut session, base, "1n << 20000n"),
            "[BigInt (oversized)]"
        );
        let symbol = value_text(&mut session, base, "Symbol(\"x\".repeat(10000))");
        assert!(symbol.len() < 512, "len={}", symbol.len());
        assert!(symbol.starts_with("Symbol("), "{symbol}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "bounded discovery took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn callable_then_export_cannot_spoof_import_namespace() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        std::fs::write(
            base.join("then.mjs"),
            "export function then(resolve, reject) { globalThis.__thenCalls++; resolve({ get x() { globalThis.__thenGetter++; return 1; } }); }\nexport const x = 1;\n",
        )
        .unwrap();
        let mut session = Runtime::new().unwrap().into_repl().unwrap();
        let _ = value_text(
            &mut session,
            base,
            "globalThis.__thenCalls = 0; globalThis.__thenGetter = 0;",
        );
        let outcome = eval(&mut session, base, "import { x } from \"./then.mjs\"");
        assert!(
            matches!(outcome.disposition, TurnDisposition::Thrown(_)),
            "{outcome:?}"
        );
        assert_eq!(
            value_text(&mut session, base, "globalThis.__thenGetter"),
            "0"
        );
        let names = session
            .complete(&parse_completion_context("x.", 2).unwrap())
            .unwrap();
        assert!(names.is_empty(), "{names:?}");
        assert_eq!(
            value_text(&mut session, base, "globalThis.__thenGetter"),
            "0"
        );
    }

    #[test]
    fn interrupt_cpu_promise_and_refed_timer_reset_the_generation() {
        fn interrupted_turn(source: &str) -> ReplSession {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().to_path_buf();
            let mut session = Runtime::new().unwrap().into_repl().unwrap();
            let handle = session.interrupt_handle();
            let thread = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                handle.interrupt();
            });
            let prepared = match session.prepare(source, origin(&base)) {
                Probe::Ready(turn) => turn,
                other => panic!("expected Ready, got {other:?}"),
            };
            let started = std::time::Instant::now();
            let outcome = session
                .evaluate(
                    prepared,
                    TurnOptions {
                        interactive: true,
                        columns: 80,
                    },
                )
                .expect("interrupt is not infrastructure failure");
            thread.join().unwrap();
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "interrupt took too long"
            );
            assert!(
                matches!(outcome.disposition, TurnDisposition::Interrupted),
                "{outcome:?}"
            );
            // The generation is poisoned and cannot run more turns.
            let Probe::Ready(next) = session.prepare("1 + 1", origin(&base)) else {
                panic!("expected plan");
            };
            let after = session
                .evaluate(
                    next,
                    TurnOptions {
                        interactive: false,
                        columns: 80,
                    },
                )
                .unwrap();
            assert!(
                matches!(after.disposition, TurnDisposition::ResetRequired(_)),
                "{after:?}"
            );
            session
        }

        drop(interrupted_turn("while (true) {}"));
        drop(interrupted_turn("await new Promise(() => {})"));
        #[cfg(feature = "node-compat")]
        drop(interrupted_turn(
            "await new Promise((resolve) => setTimeout(() => resolve(1), 60000))",
        ));
    }

    #[test]
    fn consumed_runtime_and_idle_interrupt_are_rejected_or_inert() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut runtime = Runtime::new().unwrap();
        runtime.run_source("one.js", "1 + 1").unwrap();
        assert!(matches!(runtime.into_repl(), Err(Error::RuntimeConsumed)));

        let mut session = Runtime::new().unwrap().into_repl().unwrap();
        let handle = session.interrupt_handle();
        handle.interrupt();
        assert_eq!(value_text(&mut session, base, "1 + 2"), "3");
    }

    #[test]
    fn probe_join_mode_is_reachable() {
        let dir = tempfile::tempdir().unwrap();
        let session = Runtime::new().unwrap().into_repl().unwrap();
        match session.prepare("\"abc", origin(dir.path())) {
            Probe::More(cont) => assert_eq!(cont.join, JoinMode::WithoutNewline),
            other => panic!("{other:?}"),
        }
    }
}
