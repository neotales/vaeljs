//! QuickJS REPL session adapter.
//!
//! Owns the planner, private realm helper roots, cancellation state, and
//! synchronous turn drive. QuickJS remains single-threaded; only an atomic
//! cancellation flag and a reactor wake handle escape to the reader thread.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Function, Object, Persistent, Promise, String as JsString, Value};
use vaeljs_module_policy::repl::{
    CompletionKind, CompletionQuery, Diagnostic, InterruptHandle, Origin, Palette, PreparedTurn,
    Probe, REPL_ERROR, REPL_SESSION_LIMIT, REPL_SYNTAX, Session, SessionMetadata, StyleRole,
    TurnDisposition, TurnOptions, TurnOutcome, TurnPlanner, validate_completion_result,
};

use super::{DriveStep, Error, LifecycleState, Runtime, defer_namespace, step_drive_promise};

const UNSETTLED_ROOT: &str = "top-level await could not settle";

#[derive(Clone)]
struct ReplInterrupt {
    flag: Arc<AtomicBool>,
    armed: Arc<AtomicBool>,
    wake: crate::reactor::ReactorWake,
}

impl ReplInterrupt {
    fn arm(&self) {
        self.flag.store(false, Ordering::Release);
        self.armed.store(true, Ordering::Release);
    }

    fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
    }

    fn interrupt(&self) {
        if !self.armed.load(Ordering::Acquire) {
            return;
        }
        if !self.flag.swap(true, Ordering::AcqRel) {
            self.wake.wake();
        }
    }
}

struct HelperRoots {
    helper: Option<Persistent<Object<'static>>>,
    invoke: Option<Persistent<Function<'static>>>,
    commit_success: Option<Persistent<Function<'static>>>,
    commit_failure: Option<Persistent<Function<'static>>>,
    complete: Option<Persistent<Function<'static>>>,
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

/// Consuming REPL session on the QuickJS engine.
///
/// The type is not `Send`; call it from the thread that created the runtime.
/// Only an [`InterruptHandle`] clone may be invoked from another thread.
/// Ordinary JavaScript exceptions are returned as turn dispositions, never as
/// `Err`; `Err` is reserved for infrastructure failure.
pub struct ReplSession {
    runtime: Runtime,
    planner: RefCell<TurnPlanner>,
    metadata: SessionMetadata,
    roots: HelperRoots,
    interrupt: ReplInterrupt,
    reset_required: Option<Diagnostic>,
}

impl Runtime {
    /// Consumes a fresh, non-exited runtime into an interactive REPL session.
    ///
    /// The runtime must not have been used for single-shot or session module
    /// evaluation and must not be inside an active Tokio runtime. The method
    /// installs the private REPL realm helper and returns a session that owns
    /// the engine until dropped. Each turn is capped at 1 MiB generated source
    /// and the generation at 4,096 attempted modules and 16 MiB generated
    /// source; interrupt is cooperative at JavaScript interrupt polls and
    /// discards the generation.
    pub fn into_repl(mut self) -> Result<ReplSession, Error> {
        self.check_ready_for_single_shot()?;
        self.check_not_in_tokio()?;
        self.lifecycle = LifecycleState::SessionActive;
        let interrupt_flag = Arc::clone(&self.repl_interrupt);
        let wake = self.reactor.borrow().wake_handle();
        let (roots, modules) = install_helper(&self)?;
        let modules = modules
            .into_iter()
            .filter(|specifier| specifier.starts_with("vael:") || specifier.starts_with("node:"))
            .collect();
        let metadata = SessionMetadata::new(1, modules, Palette::allowlisted());
        Ok(ReplSession {
            runtime: self,
            planner: RefCell::new(TurnPlanner::new(1)),
            metadata,
            roots,
            interrupt: ReplInterrupt {
                flag: interrupt_flag,
                armed: Arc::new(AtomicBool::new(false)),
                wake,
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
        if self.runtime.exit_state.borrow().exited {
            return Ok(TurnOutcome::new(TurnDisposition::Exited(
                self.runtime.exit_state.borrow().exit_code.unwrap_or(0),
            )));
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
        let Some(name) = prepared.module_path().to_str().map(ToOwned::to_owned) else {
            return Ok(TurnOutcome::new(TurnDisposition::Invalid(
                Diagnostic::new(
                    REPL_SYNTAX,
                    "synthetic module path is not representable as UTF-8",
                )
                .with_origin(prepared.origin().display_path.display().to_string()),
            )));
        };
        if self.runtime.loaded_specifiers.contains(&name) {
            return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                Diagnostic::new(
                    REPL_SESSION_LIMIT,
                    "attempted module id was already consumed",
                )
                .with_origin(prepared.origin().display_path.display().to_string()),
            )));
        }
        self.interrupt.arm();
        let outcome = self.run_turn(&prepared, &name, &options);
        self.interrupt.disarm();
        self.interrupt.flag.store(false, Ordering::Release);
        match outcome {
            Ok(outcome) => {
                if matches!(outcome.disposition, TurnDisposition::Interrupted) {
                    self.mark_reset_required(Diagnostic::new(
                        "REPL_INTERRUPTED",
                        "session was interrupted; create a new generation",
                    ));
                    self.clear_engine_state();
                }
                Ok(outcome)
            }
            Err(err) => {
                self.mark_reset_required(Diagnostic::new(REPL_SESSION_LIMIT, err.to_string()));
                self.clear_engine_state();
                Err(err)
            }
        }
    }

    /// Returns getter-free completion candidates for a lexical query.
    pub fn complete(&self, query: &CompletionQuery) -> Result<Vec<String>, Error> {
        if self.reset_required.is_some() || !query.is_within_limits() {
            return Ok(Vec::new());
        }
        let Some(complete_root) = &self.roots.complete else {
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
        let complete_root = complete_root.clone();
        let result = self
            .runtime
            .ctx()
            .with(|ctx| -> rquickjs::Result<Vec<String>> {
                let function = complete_root.restore(&ctx)?;
                let value: Value<'_> = function.call((kind, prefix, root, segments))?;
                let Some(array) = value.into_array() else {
                    return Ok(Vec::new());
                };
                let mut raw = Vec::new();
                for index in 0..array.len().min(128) {
                    let Ok(item) = array.get::<Value>(index) else {
                        continue;
                    };
                    if !item.is_string() {
                        continue;
                    }
                    if let Ok(text) = JsString::from_value(item).and_then(|text| text.to_string()) {
                        raw.push(text);
                    }
                }
                Ok(validate_completion_result(query, raw))
            });
        match result {
            Ok(values) => Ok(values),
            Err(_) => {
                self.runtime
                    .ctx()
                    .with(|ctx| super::clear_pending_exception(&ctx));
                Ok(Vec::new())
            }
        }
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
        self.runtime.exit_state.borrow().exit_code
    }

    fn mark_reset_required(&mut self, mut diagnostic: Diagnostic) {
        if diagnostic.origin.is_none() {
            diagnostic.origin = Some("<repl>".to_string());
        }
        if self.reset_required.is_none() {
            self.reset_required = Some(diagnostic);
        }
    }

    fn clear_engine_state(&mut self) {
        self.runtime.clear_timer_roots();
        self.runtime.clear_rejection_roots();
        self.roots.clear();
    }

    fn drive_promise(
        &self,
        label: &str,
        promise_root: Persistent<Promise<'static>>,
        jobs: &mut usize,
        drain_trailing: bool,
        trailing: Option<Duration>,
        interactive_idle: bool,
    ) -> Result<Persistent<Value<'static>>, Error> {
        let runtime = &self.runtime;
        #[cfg(feature = "remote")]
        let redactions = runtime.redactions.as_ref();
        let memory_limited = runtime.memory_limit.is_some();
        let mut settled_output: Option<Persistent<Value<'static>>> = None;
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let termination_flag = runtime
            .worker_termination
            .borrow()
            .as_ref()
            .map(|signal| Arc::clone(signal.flag()));
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let termination = termination_flag.as_deref();
        #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
        let termination = None;
        let cancel_flag = &self.interrupt.flag;
        runtime.ctx().with(|ctx| {
            match step_drive_promise(
                &ctx,
                label,
                &promise_root,
                UNSETTLED_ROOT,
                drain_trailing,
                true,
                jobs,
                &mut settled_output,
                &runtime.exit_state,
                termination,
                &runtime.reactor,
                memory_limited,
                &runtime.oom_flag,
                &runtime.interrupted,
                #[cfg(feature = "vael-test")]
                &runtime.rejections,
                #[cfg(feature = "remote")]
                redactions,
                Some(cancel_flag.as_ref()),
                interactive_idle,
                trailing,
            )? {
                DriveStep::Ready(value) => Ok(value),
                DriveStep::Wait => {
                    unreachable!("wait_in_place=true handles all parks synchronously")
                }
            }
        })
    }

    fn run_turn(
        &mut self,
        prepared: &PreparedTurn,
        name: &str,
        options: &TurnOptions,
    ) -> Result<TurnOutcome, Error> {
        let origin = prepared.origin();
        let origin_display = origin.display_path.display().to_string();
        let mut jobs = 0usize;
        let generated = prepared.generated_source();

        self.runtime.lifecycle = LifecycleState::SessionLoadIncomplete;
        self.runtime.loaded_specifiers.insert(name.to_owned());
        let source_bytes = self.runtime.prepare_source_for_load(name, generated)?;
        let display_name = super::entry_display_name(name);
        let meta = super::entry_meta_url(name);
        let evaluated = match self.runtime.declare_and_eval(
            name,
            &display_name,
            source_bytes,
            Some(&meta),
            defer_namespace,
        ) {
            Ok(evaluated) => evaluated,
            Err(err) => {
                self.runtime.clear_engine_state_on_error();
                return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new(REPL_SYNTAX, err.to_string()).with_origin(origin_display),
                )));
            }
        };

        if let Err(err) = self.drive_promise(
            &display_name,
            evaluated.promise.clone(),
            &mut jobs,
            false,
            None,
            false,
        ) {
            if self.runtime.exit_state.borrow().exited {
                return Ok(TurnOutcome::new(TurnDisposition::Exited(
                    self.runtime.exit_state.borrow().exit_code.unwrap_or(0),
                )));
            }
            if self.interrupt.flag.load(Ordering::Acquire) {
                self.runtime
                    .ctx()
                    .with(|ctx| super::clear_pending_exception(&ctx));
                return Ok(TurnOutcome::new(TurnDisposition::Interrupted));
            }
            return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                Diagnostic::new(REPL_SESSION_LIMIT, err.to_string()).with_origin(origin_display),
            )));
        }

        if self.runtime.exit_state.borrow().exited {
            return Ok(TurnOutcome::new(TurnDisposition::Exited(
                self.runtime.exit_state.borrow().exit_code.unwrap_or(0),
            )));
        }

        // Extract the default export factory from the inert module namespace.
        let factory =
            self.runtime
                .ctx()
                .with(|ctx| -> rquickjs::Result<Persistent<Function<'static>>> {
                    let get = evaluated
                        .namespace
                        .restore(&ctx)
                        .map_err(|_| rquickjs::Error::Unknown)?;
                    let namespace: Object = get.call(())?;
                    let default_value: Value = namespace.get("default")?;
                    let Some(function) = default_value.into_function() else {
                        return Err(rquickjs::Error::Unknown);
                    };
                    Ok(Persistent::save(&ctx, function))
                });
        let factory = match factory {
            Ok(factory) => factory,
            Err(_) => {
                self.runtime
                    .ctx()
                    .with(|ctx| super::clear_pending_exception(&ctx));
                return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new(REPL_SYNTAX, "turn module has no default factory")
                        .with_origin(origin_display),
                )));
            }
        };

        // Call the private async invoke(factory).
        let Some(invoke_root) = &self.roots.invoke else {
            return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                Diagnostic::new(REPL_SYNTAX, "REPL helper is not initialized")
                    .with_origin(origin_display),
            )));
        };
        let invoke_root = invoke_root.clone();
        let invoked =
            self.runtime
                .ctx()
                .with(|ctx| -> rquickjs::Result<Persistent<Promise<'static>>> {
                    let function = invoke_root.restore(&ctx)?;
                    let factory_fn = factory.restore(&ctx)?;
                    let value: Value<'_> = function.call((factory_fn,))?;
                    let Some(promise) = value.into_promise() else {
                        return Err(rquickjs::Error::Unknown);
                    };
                    Ok(Persistent::save(&ctx, promise))
                });
        let root_promise = match invoked {
            Ok(promise) => promise,
            Err(_) => {
                if self.runtime.exit_state.borrow().exited {
                    return Ok(TurnOutcome::new(TurnDisposition::Exited(
                        self.runtime.exit_state.borrow().exit_code.unwrap_or(0),
                    )));
                }
                if self.interrupt.flag.load(Ordering::Acquire) {
                    self.runtime
                        .ctx()
                        .with(|ctx| super::clear_pending_exception(&ctx));
                    return Ok(TurnOutcome::new(TurnDisposition::Interrupted));
                }
                self.runtime
                    .ctx()
                    .with(|ctx| super::clear_pending_exception(&ctx));
                return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new(REPL_SYNTAX, "REPL invoke failed").with_origin(origin_display),
                )));
            }
        };

        let boxed = match self.drive_promise(
            &display_name,
            root_promise,
            &mut jobs,
            true,
            Some(Duration::from_millis(25)),
            options.interactive,
        ) {
            Ok(value) => value,
            Err(err) => {
                if self.runtime.exit_state.borrow().exited {
                    return Ok(TurnOutcome::new(TurnDisposition::Exited(
                        self.runtime.exit_state.borrow().exit_code.unwrap_or(0),
                    )));
                }
                if self.interrupt.flag.load(Ordering::Acquire) {
                    self.runtime
                        .ctx()
                        .with(|ctx| super::clear_pending_exception(&ctx));
                    return Ok(TurnOutcome::new(TurnDisposition::Interrupted));
                }
                let _ = err;
                return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new("REPL_UNSETTLED", "turn promise did not settle")
                        .with_origin(origin_display),
                )));
            }
        };

        if self.interrupt.flag.load(Ordering::Acquire) {
            self.runtime
                .ctx()
                .with(|ctx| super::clear_pending_exception(&ctx));
            return Ok(TurnOutcome::new(TurnDisposition::Interrupted));
        }
        if self.runtime.exit_state.borrow().exited {
            return Ok(TurnOutcome::new(TurnDisposition::Exited(
                self.runtime.exit_state.borrow().exit_code.unwrap_or(0),
            )));
        }

        let expected_names: Vec<String> = prepared
            .new_bindings()
            .iter()
            .map(|binding| binding.name.clone())
            .collect();
        let columns = options.columns as f64;
        let interactive = options.interactive;
        let commit_success = self.roots.commit_success.clone();
        let commit_failure = self.roots.commit_failure.clone();
        let committed = self
            .runtime
            .ctx()
            .with(|ctx| -> rquickjs::Result<Committed> {
                let box_value = boxed.restore(&ctx)?;
                let Some(box_object) = box_value.clone().into_object() else {
                    return Err(rquickjs::Error::Unknown);
                };
                let box_kind: String = box_object.get("_vael_repl_box_kind")?;
                let record: Object = if box_kind == "_vael_repl_box_ok" {
                    let Some(function_root) = &commit_success else {
                        return Err(rquickjs::Error::Unknown);
                    };
                    let function = function_root.clone().restore(&ctx)?;
                    let names = Array::new(ctx.clone())?;
                    crate::native::set_null_proto(&ctx, names.as_object())?;
                    for (index, name) in expected_names.iter().enumerate() {
                        names.set(index, name.as_str())?;
                    }
                    function.call((box_value, names, columns, interactive))?
                } else if box_kind == "_vael_repl_box_fail" {
                    let Some(function_root) = &commit_failure else {
                        return Err(rquickjs::Error::Unknown);
                    };
                    let function = function_root.clone().restore(&ctx)?;
                    function.call((box_value, columns, interactive))?
                } else {
                    return Err(rquickjs::Error::Unknown);
                };
                let read_bounded = |name: &str| -> Option<String> {
                    let value: Value = record.get(name).ok()?;
                    if !value.is_string() {
                        return None;
                    }
                    let text = JsString::from_value(value).ok()?.to_string().ok()?;
                    (text.len() <= 256 * 1024).then_some(text)
                };
                let kind = read_bounded("kind").ok_or(rquickjs::Error::Unknown)?;
                let text = read_bounded("text").unwrap_or_default();
                let role = read_bounded("role").unwrap_or_default();
                let message = read_bounded("message");
                Ok(Committed {
                    kind,
                    text,
                    role,
                    message,
                })
            });
        let committed = match committed {
            Ok(committed) => committed,
            Err(_) => {
                self.runtime
                    .ctx()
                    .with(|ctx| super::clear_pending_exception(&ctx));
                return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new(REPL_SYNTAX, "REPL commit failed").with_origin(origin_display),
                )));
            }
        };

        // Detached unhandled rejections are reported separately and do not
        // replace the turn outcome or update `_error`.
        let mut detached = Vec::new();
        if let Err(error) = self
            .runtime
            .report_unhandled_rejections(display_name.clone())
        {
            detached.push(
                Diagnostic::new(REPL_ERROR, error.to_string()).with_origin(origin_display.clone()),
            );
        }

        let outcome = match committed.kind.as_str() {
            "value" => {
                if let Err(diag) = self
                    .planner
                    .borrow_mut()
                    .commit_bindings(prepared.new_bindings())
                {
                    return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(diag)));
                }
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
                return Ok(TurnOutcome::new(TurnDisposition::ResetRequired(
                    Diagnostic::new(REPL_SYNTAX, "unknown REPL commit result")
                        .with_origin(origin_display),
                )));
            }
        };
        self.runtime.lifecycle = LifecycleState::SessionActive;
        Ok(outcome)
    }
}

struct Committed {
    kind: String,
    text: String,
    role: String,
    message: Option<String>,
}

impl Drop for ReplSession {
    fn drop(&mut self) {
        self.interrupt.disarm();
        self.interrupt.flag.store(false, Ordering::Release);
        // Release helper roots while the QuickJS context is still alive.
        self.roots.clear();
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

impl Runtime {
    fn clear_engine_state_on_error(&self) {
        self.clear_timer_roots();
        self.clear_rejection_roots();
    }
}

fn repl_is_proxy<'js>(value: Opt<Value<'js>>) -> bool {
    value.0.is_some_and(|value| value.is_proxy())
}

fn repl_is_promise<'js>(value: Opt<Value<'js>>) -> bool {
    value.0.is_some_and(|value| value.is_promise())
}

fn repl_is_error<'js>(value: Opt<Value<'js>>) -> bool {
    value.0.is_some_and(|value| value.is_error())
}

fn repl_get_env<'js>(ctx: Ctx<'js>, name: Opt<Value<'js>>) -> rquickjs::Result<Value<'js>> {
    let Some(value) = name.0 else {
        return Ok(Value::new_undefined(ctx));
    };
    if !value.is_string() {
        return Ok(Value::new_undefined(ctx));
    }
    let Ok(name) = JsString::from_value(value).and_then(|name| name.to_string()) else {
        return Ok(Value::new_undefined(ctx));
    };
    if !matches!(name.as_str(), "NO_COLOR" | "TERM" | "FORCE_COLOR") {
        return Ok(Value::new_undefined(ctx));
    }
    match std::env::var(&name) {
        Ok(value) => Ok(JsString::from_str(ctx, &value)?.into_value()),
        Err(_) => Ok(Value::new_undefined(ctx)),
    }
}

fn install_helper(runtime: &Runtime) -> Result<(HelperRoots, Vec<String>), Error> {
    runtime
        .ctx()
        .with(|ctx| -> rquickjs::Result<(HelperRoots, Vec<String>)> {
            let fmt_factory: Function = ctx.eval(vaeljs_builtins::fmt::INSTALLER_SOURCE)?;
            let fmt_bundle: Object = fmt_factory.call(())?;
            let fmt_module: Object = fmt_bundle.get(vaeljs_builtins::fmt::SPECIFIER)?;
            let ansi_factory: Function = ctx.eval(vaeljs_builtins::ansi::INSTALLER_SOURCE)?;
            let ansi_module: Object = ansi_factory.call(())?;

            let modules_value: Value = ctx.eval("Vael.getBuiltInModulesList()")?;
            let Some(modules_array) = modules_value.clone().into_array() else {
                return Err(rquickjs::Error::Unknown);
            };
            let mut modules = Vec::new();
            for index in 0..modules_array.len() {
                if let Ok(specifier) = modules_array.get::<String>(index) {
                    modules.push(specifier);
                }
            }

            let installer: Function = ctx.eval(vaeljs_builtins::repl::INSTALLER_SOURCE)?;
            let host = crate::native::new_null_proto_object(&ctx)?;
            crate::native::define_own_prop(&ctx, &host, "fmt", fmt_module)?;
            crate::native::define_own_prop(&ctx, &host, "ansi", ansi_module)?;
            crate::native::define_own_prop(&ctx, &host, "global", ctx.globals())?;
            crate::native::define_own_prop(&ctx, &host, "modules", modules_array)?;
            crate::native::define_own_prop(
                &ctx,
                &host,
                "isProxy",
                Function::new(ctx.clone(), repl_is_proxy)?,
            )?;
            crate::native::define_own_prop(
                &ctx,
                &host,
                "isPromise",
                Function::new(ctx.clone(), repl_is_promise)?,
            )?;
            crate::native::define_own_prop(
                &ctx,
                &host,
                "isError",
                Function::new(ctx.clone(), repl_is_error)?,
            )?;
            crate::native::define_own_prop(
                &ctx,
                &host,
                "getEnv",
                Function::new(ctx.clone(), repl_get_env)?,
            )?;
            crate::native::freeze_native(&ctx, &host)?;

            let helper: Object = installer.call((host,))?;
            let invoke: Function = helper.get("invoke")?;
            let commit_success: Function = helper.get("commitSuccess")?;
            let commit_failure: Function = helper.get("commitFailure")?;
            let complete: Function = helper.get("complete")?;
            let roots = HelperRoots {
                helper: Some(Persistent::save(&ctx, helper)),
                invoke: Some(Persistent::save(&ctx, invoke)),
                commit_success: Some(Persistent::save(&ctx, commit_success)),
                commit_failure: Some(Persistent::save(&ctx, commit_failure)),
                complete: Some(Persistent::save(&ctx, complete)),
            };
            Ok((roots, modules))
        })
        .map_err(|error| Error::Init {
            message: error.to_string(),
        })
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
            value_text(&mut session, base, "const { a: answer } = _"),
            "undefined"
        );
        // `_` holds the successful value 43; destructuring from _ should be 43.
        let _ = Session::metadata(&session);

        let mut fresh = Runtime::new().unwrap().into_repl().unwrap();
        assert_eq!(
            value_text(
                &mut fresh,
                base,
                "const x: number = await Promise.resolve(42)"
            ),
            "undefined"
        );
        assert_eq!(value_text(&mut fresh, base, "x + 1"), "43");
        assert_eq!(value_text(&mut fresh, base, "const n = 0; n"), "0");
        assert_eq!(
            value_text(
                &mut fresh,
                base,
                "let count = 0; function inc() { return ++count }"
            ),
            "undefined"
        );
        assert_eq!(value_text(&mut fresh, base, "count = 4"), "4");
        assert_eq!(value_text(&mut fresh, base, "inc()"), "5");
        assert_eq!(value_text(&mut fresh, base, "const c = 1; c"), "1");
        let err = assert_thrown(eval(&mut fresh, base, "c = 2"));
        assert!(
            err.to_lowercase().contains("setter")
                || err.to_lowercase().contains("read-only")
                || err.to_lowercase().contains("property"),
            "{err}"
        );
        assert_eq!(value_text(&mut fresh, base, "c"), "1");
        assert_eq!(
            value_text(
                &mut fresh,
                base,
                "const { a, b = 2, ...rest } = { a: 1, b: 3, c: 4 }; a + b"
            ),
            "4"
        );
        assert_eq!(value_text(&mut fresh, base, "rest.c"), "4");
        assert_eq!(
            value_text(&mut fresh, base, "{ var visible = 9; let hidden = 1; }"),
            "undefined"
        );
        assert_eq!(value_text(&mut fresh, base, "visible"), "9");
        assert!(matches!(
            eval(&mut fresh, base, "hidden").disposition,
            TurnDisposition::Thrown(_)
        ));
        // Failed turn publishes no ghost, preserves n++, and keeps _error identity.
        assert_eq!(
            value_text(&mut fresh, base, "const sentinel = { tag: 1 }"),
            "undefined"
        );
        assert_eq!(
            value_text(&mut fresh, base, "let counter2 = 0"),
            "undefined"
        );
        assert_thrown(eval(
            &mut fresh,
            base,
            "const ghost = 1; counter2++; throw sentinel",
        ));
        assert_eq!(value_text(&mut fresh, base, "counter2"), "1");
        assert_eq!(value_text(&mut fresh, base, "typeof ghost"), "'undefined'");
        assert_eq!(value_text(&mut fresh, base, "_error === sentinel"), "true");
        // _error survives a successful turn and _ stays last successful result.
        assert_eq!(value_text(&mut fresh, base, "1 + 1"), "2");
        assert_eq!(value_text(&mut fresh, base, "_"), "2");
        assert_eq!(value_text(&mut fresh, base, "_error === sentinel"), "true");
        assert_eq!(value_text(&mut fresh, base, "_"), "true");
        // _ override disables automatic updates.
        assert_eq!(value_text(&mut fresh, base, "_ = 10"), "10");
        assert_eq!(value_text(&mut fresh, base, "3 + 4"), "7");
        assert_eq!(value_text(&mut fresh, base, "_"), "10");
        // Rejected final promise is Thrown with _error updated.
        assert_thrown(eval(
            &mut fresh,
            base,
            "await Promise.reject(new Error(\"oops\"))",
        ));
        assert_eq!(value_text(&mut fresh, base, "_error.message"), "'oops'");
    }

    #[test]
    fn imports_and_event_loop_on_lite() {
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
        #[cfg(feature = "vael-fs")]
        {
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
            assert_eq!(
                value_text(
                    &mut session,
                    base,
                    "typeof (await import(\"vael:fs\")).readFileSync"
                ),
                "'function'"
            );
        }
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
        // Duplicate binding keeps prior bindings intact.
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
        let query = parse_completion_context("obj.", 4).unwrap();
        let names = session.complete(&query).unwrap();
        assert!(names.contains(&"visible".to_string()), "{names:?}");
        assert!(names.contains(&"secret".to_string()), "{names:?}");
        assert_eq!(
            value_text(&mut session, base, "globalThis.__getterCount"),
            "0"
        );

        // Accessor shadowing a prototype data property stops resolution.
        let _ = value_text(
            &mut session,
            base,
            "const proto = { x: { deep: 1 } }; const child = Object.create(proto); Object.defineProperty(child, \"x\", { get() { globalThis.__getterCount++; return { other: 2 }; } });",
        );
        let query = parse_completion_context("child.x.", 8).unwrap();
        assert!(session.complete(&query).unwrap().is_empty());
        assert_eq!(
            value_text(&mut session, base, "globalThis.__getterCount"),
            "0"
        );

        // Proxy roots and proxies encountered by reflection are rejected without traps.
        let _ = value_text(
            &mut session,
            base,
            "globalThis.__trapCount = 0; const handler = new Proxy({}, { get(t, k) { globalThis.__trapCount++; return undefined; }, ownKeys(t) { globalThis.__trapCount++; return [\"a\"]; }, getOwnPropertyDescriptor(t, k) { globalThis.__trapCount++; return { value: 1, configurable: true, enumerable: true }; }, getPrototypeOf(t) { globalThis.__trapCount++; return null; }, has(t, k) { globalThis.__trapCount++; return false; } }); const prox = new Proxy({ a: 1, b: 2 }, handler);",
        );
        let query = parse_completion_context("prox.", 5).unwrap();
        assert!(session.complete(&query).unwrap().is_empty());
        assert_eq!(
            value_text(&mut session, base, "globalThis.__trapCount"),
            "0"
        );

        let command = session
            .complete(&parse_completion_context(".he", 3).unwrap())
            .unwrap();
        assert_eq!(command, vec!["help".to_string()]);
        let module = session
            .complete(&parse_completion_context("import(\"vael:f", 14).unwrap())
            .unwrap();
        #[cfg(feature = "vael-fs")]
        assert!(module.iter().any(|name| name == "vael:fs"), "{module:?}");
        #[cfg(feature = "vael-fmt")]
        assert!(module.iter().any(|name| name == "vael:fmt"), "{module:?}");
        #[cfg(not(any(feature = "vael-fs", feature = "vael-fmt")))]
        assert!(module.is_empty(), "{module:?}");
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
        use std::sync::atomic::AtomicBool;

        fn interrupted_turn(source: &str) -> ReplSession {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().to_path_buf();
            let mut session = Runtime::new().unwrap().into_repl().unwrap();
            let handle = session.interrupt_handle();
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let thread = std::thread::spawn(move || {
                let started = std::time::Instant::now();
                while !thread_stop.load(Ordering::Acquire) {
                    if started.elapsed() > Duration::from_millis(80) {
                        handle.interrupt();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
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
            stop.store(true, Ordering::Release);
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
            let next = session.prepare("1 + 1", origin(&base));
            let Probe::Ready(next) = next else {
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
