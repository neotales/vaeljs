//! Main-realm VM only. deno_core's isolate callbacks assume any entered context
//! has its Deno realm slots (notably promise rejection and Error formatting).
//! Creating a bare V8 context here would violate those assumptions.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use deno_core::{JsRuntime, op2, v8};
use vaeljs_node_core::vm::{
    Deadlines, MAX_METADATA_BYTES, MAX_PARAMETERS, MAX_SCRIPT_BYTES, ORIGIN_PREFIX,
};

use crate::runtime::ProcessExitState;

#[derive(Default)]
struct Monitor {
    state: Mutex<Timer>,
    changed: Condvar,
}

#[derive(Default)]
struct Timer {
    frames: Deadlines,
    running: bool,
}

pub(crate) struct VmState {
    next_origin: Cell<u64>,
    monitor: Arc<Monitor>,
    oom: Arc<AtomicBool>,
    exit: Rc<RefCell<ProcessExitState>>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<crate::runtime::WorkerTermination>,
}

impl VmState {
    pub(crate) fn new(
        oom: Arc<AtomicBool>,
        exit: Rc<RefCell<ProcessExitState>>,
        #[cfg(not(target_arch = "wasm32"))] worker: Option<crate::runtime::WorkerTermination>,
    ) -> Self {
        Self {
            next_origin: Cell::new(0),
            monitor: Arc::default(),
            oom,
            exit,
            #[cfg(not(target_arch = "wasm32"))]
            worker,
        }
    }

    fn external_termination(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if crate::worker_threads::is_current_worker_closing()
            || self
                .worker
                .as_ref()
                .is_some_and(|worker| worker.is_terminated())
        {
            return true;
        }
        self.oom.load(Ordering::Acquire) || self.exit.borrow().exited
    }

    fn acknowledge_deadline(&self, acknowledge: impl FnOnce() -> bool) -> bool {
        let action = || !self.external_termination() && acknowledge();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(worker) = &self.worker {
            return worker.serialize_interrupt(action);
        }
        action()
    }

    fn enter<'s>(&self, scope: &mut v8::PinScope<'s, '_>, timeout: u32) -> Option<Frame> {
        let monitor = &self.monitor;
        let mut timer = monitor.state.lock().unwrap();
        let Some(index) = timer.frames.push(timeout) else {
            vm_error(scope, "ERR_VM_RECURSION", "Too many nested VM calls");
            return None;
        };
        let mut frame = Frame {
            monitor: Arc::clone(monitor),
            index,
            popped: false,
            thread: None,
        };
        if timeout != 0 && !timer.running {
            let handle = scope.thread_safe_handle();
            let shared = Arc::clone(monitor);
            match thread::Builder::new().spawn(move || watch(shared, handle)) {
                Ok(thread) => {
                    timer.running = true;
                    frame.thread = Some(thread);
                }
                Err(_) => {
                    drop(timer);
                    vm_error(
                        scope,
                        "ERR_VM_WATCHDOG",
                        "Unable to start VM deadline monitor",
                    );
                    return None;
                }
            }
        }
        monitor.changed.notify_one();
        Some(frame)
    }
}

fn watch(monitor: Arc<Monitor>, isolate: v8::IsolateHandle) {
    let mut timer = monitor.state.lock().unwrap();
    while timer.running {
        if timer.frames.expired().is_none()
            && let Some((deadline, _)) = timer.frames.earliest()
        {
            if timer.frames.interrupt() {
                // Holding the same mutex as pop prevents a stale interrupt
                // from being issued for a call that has already returned.
                isolate.terminate_execution();
            } else {
                let remaining = deadline.saturating_duration_since(Instant::now());
                (timer, _) = monitor.changed.wait_timeout(timer, remaining).unwrap();
                continue;
            }
        }
        timer = monitor.changed.wait(timer).unwrap();
    }
}

struct Frame {
    monitor: Arc<Monitor>,
    index: usize,
    popped: bool,
    thread: Option<JoinHandle<()>>,
}

impl Frame {
    fn pop(&mut self, acknowledge: impl FnOnce() -> bool) -> bool {
        self.popped = true;
        let mut timer = self.monitor.state.lock().unwrap();
        // Acknowledge this frame's request before pop makes the next
        // deadline eligible. Never clear an interruption for an outer frame.
        let timed_out = timer.frames.expired() == Some(self.index) && acknowledge();
        timer.frames.pop(self.index);
        if self.thread.is_some() {
            timer.running = false;
        }
        self.monitor.changed.notify_one();
        drop(timer);
        if let Some(thread) = self.thread.take() {
            thread.join().expect("VM deadline monitor");
        }
        timed_out
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if !self.popped {
            self.pop(|| false);
        }
    }
}

fn state(scope: &mut v8::PinScope<'_, '_>) -> Rc<VmState> {
    JsRuntime::op_state_from(scope)
        .borrow()
        .borrow::<Rc<VmState>>()
        .clone()
}

fn vm_error(scope: &mut v8::PinScope<'_, '_>, code: &str, message: &str) {
    let Some(message) = v8::String::new(scope, message) else {
        return;
    };
    let exception = v8::Exception::error(scope, message);
    if let (Ok(error), Some(key), Some(value)) = (
        v8::Local::<v8::Object>::try_from(exception),
        v8::String::new(scope, "code"),
        v8::String::new(scope, code),
    ) {
        error.define_own_property(scope, key.into(), value.into(), v8::PropertyAttribute::NONE);
    }
    scope.throw_exception(exception);
}

fn valid_size(scope: &mut v8::PinScope<'_, '_>, text: v8::Local<v8::String>, max: usize) -> bool {
    if text.length() <= max && text.utf8_length(scope) <= max {
        true
    } else {
        vm_error(
            scope,
            "ERR_OUT_OF_RANGE",
            "VM source or metadata exceeds its byte limit",
        );
        false
    }
}

fn origin<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &VmState,
    display: &DisplayOptions,
) -> Option<v8::ScriptOrigin<'s>> {
    let serial = state.next_origin.get();
    state.next_origin.set(serial.checked_add(1)?);
    let name = v8::String::new(scope, &format!("{ORIGIN_PREFIX}{serial}"))?;
    let options = deno_core::create_host_defined_options_with_kind(
        scope,
        deno_core::host_defined_options_kind::VM_DYNAMIC_IMPORT_MISSING,
    );
    let (line, column) = display.engine_offsets();
    Some(v8::ScriptOrigin::new(
        scope,
        name.into(),
        line,
        column,
        false,
        -1,
        None,
        false,
        false,
        false,
        Some(options),
    ))
}

struct DisplayOptions {
    line: i32,
    column: i32,
    enabled: bool,
}

impl DisplayOptions {
    fn read(scope: &mut v8::PinScope<'_, '_>, options: v8::Local<v8::Array>) -> Option<Self> {
        Some(Self {
            line: options.get_index(scope, 0)?.int32_value(scope)?,
            column: options.get_index(scope, 1)?.int32_value(scope)?,
            enabled: options.get_index(scope, 2)?.is_true(),
        })
    }

    fn engine_offsets(&self) -> (i32, i32) {
        // V8 stores offsets as Smis and adds source positions using signed
        // integers. Keep headroom for any source within our byte limit;
        // translate the full signed i32 range in diagnostic metadata.
        fn bounded(offset: i32) -> i32 {
            const MAX_ENGINE_OFFSET: i32 = 1 << 29;
            if (0..=MAX_ENGINE_OFFSET).contains(&offset) {
                offset
            } else {
                0
            }
        }
        (bounded(self.line), bounded(self.column))
    }
}

fn annotate<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    exception: v8::Local<'s, v8::Value>,
    message: v8::Local<'s, v8::Message>,
    resource: Option<v8::Local<'s, v8::Value>>,
    filename: v8::Local<'s, v8::String>,
    display: &DisplayOptions,
) {
    if !exception.is_native_error()
        || !resource.is_some_and(|name| {
            message
                .get_script_resource_name(scope)
                .is_some_and(|source| source.strict_equals(name))
        })
    {
        return;
    }
    let Ok(error) = v8::Local::<v8::Object>::try_from(exception) else {
        return;
    };
    let Some(location_key) = v8::String::new(scope, "vmLocation") else {
        return;
    };
    if error.has_own_property(scope, location_key.into()) != Some(false) {
        return;
    }
    let (engine_line, engine_column) = display.engine_offsets();
    let Some(line) = message.get_line_number(scope) else {
        return;
    };
    let source_line = line as i64 - i64::from(engine_line);
    let mut column = i64::from(message.get_start_column() as i32) + 1;
    if source_line == 1 {
        column += i64::from(display.column) - i64::from(engine_column);
    }
    let line = v8::Number::new(scope, (source_line + i64::from(display.line)) as f64);
    let column = v8::Number::new(scope, column as f64);
    let location = v8::Object::new(scope);
    for (key, value) in [
        ("filename", filename.into()),
        ("line", line.into()),
        ("column", column.into()),
    ] {
        let Some(key) = v8::String::new(scope, key) else {
            return;
        };
        location.define_own_property(scope, key.into(), value, v8::PropertyAttribute::NONE);
    }
    // The stack and its native script name remain untouched.
    error.define_own_property(
        scope,
        location_key.into(),
        location.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
}

#[op2(nofast, reentrant)]
pub(crate) fn op_node_vm_check<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    code: v8::Local<'s, v8::String>,
    filename: v8::Local<'s, v8::String>,
    options: v8::Local<'s, v8::Array>,
) {
    if valid_size(scope, code, MAX_SCRIPT_BYTES) && valid_size(scope, filename, MAX_METADATA_BYTES)
    {
        let state = state(scope);
        if let Some(options) = DisplayOptions::read(scope, options)
            && let Some(origin) = origin(scope, &state, &options)
        {
            v8::tc_scope!(let tc, scope);
            v8::Script::compile(tc, code, Some(&origin));
            if tc.has_caught() {
                if !tc.has_terminated()
                    && options.enabled
                    && let (Some(error), Some(message)) = (tc.exception(), tc.message())
                {
                    annotate(
                        tc,
                        error,
                        message,
                        origin.resource_name(),
                        filename,
                        &options,
                    );
                }
                tc.rethrow();
            }
        }
    }
}

#[op2(reentrant)]
pub(crate) fn op_node_vm_run<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    code: v8::Local<'s, v8::String>,
    filename: v8::Local<'s, v8::String>,
    options: v8::Local<'s, v8::Array>,
    target: v8::Local<'s, v8::Value>,
    timeout: u32,
) -> Option<v8::Local<'s, v8::Value>> {
    if !target.is_null() {
        vm_error(
            scope,
            "ERR_NOT_IMPLEMENTED",
            "V8 guest realms are unavailable",
        );
        return None;
    }
    if !valid_size(scope, code, MAX_SCRIPT_BYTES)
        || !valid_size(scope, filename, MAX_METADATA_BYTES)
    {
        return None;
    }
    let state = state(scope);
    let options = DisplayOptions::read(scope, options)?;
    let origin = origin(scope, &state, &options)?;
    let mut frame = state.enter(scope, timeout)?;
    {
        v8::tc_scope!(let tc, scope);
        let result = v8::Script::compile(tc, code, Some(&origin)).and_then(|script| script.run(tc));
        let timed_out = frame.pop(|| {
            state.acknowledge_deadline(|| {
                if tc.has_terminated() {
                    tc.cancel_terminate_execution();
                    tc.reset();
                    true
                } else {
                    // Withdraw a pending stack-guard request without
                    // resetting an ordinary result or exception. If V8 is
                    // already terminating outside this TryCatch, leave it so.
                    if !tc.is_execution_terminating() {
                        tc.cancel_terminate_execution();
                    }
                    false
                }
            })
        });
        if !timed_out {
            if tc.has_caught() {
                if !tc.has_terminated()
                    && options.enabled
                    && let (Some(error), Some(message)) = (tc.exception(), tc.message())
                {
                    annotate(
                        tc,
                        error,
                        message,
                        origin.resource_name(),
                        filename,
                        &options,
                    );
                }
                tc.rethrow();
            }
            return result;
        }
    }
    vm_error(
        scope,
        "ERR_SCRIPT_EXECUTION_TIMEOUT",
        "Script execution timed out",
    );
    None
}

#[op2(reentrant)]
pub(crate) fn op_node_vm_compile_function<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    body: v8::Local<'s, v8::String>,
    filename: v8::Local<'s, v8::String>,
    options: v8::Local<'s, v8::Array>,
    target: v8::Local<'s, v8::Value>,
    params: v8::Local<'s, v8::Array>,
    extensions: v8::Local<'s, v8::Array>,
) -> Option<v8::Local<'s, v8::Value>> {
    if !target.is_null() {
        vm_error(
            scope,
            "ERR_NOT_IMPLEMENTED",
            "V8 guest realms are unavailable",
        );
        return None;
    }
    if !valid_size(scope, body, MAX_SCRIPT_BYTES)
        || !valid_size(scope, filename, MAX_METADATA_BYTES)
    {
        return None;
    }
    if params.length() as usize > MAX_PARAMETERS || extensions.length() as usize > MAX_PARAMETERS {
        vm_error(
            scope,
            "ERR_OUT_OF_RANGE",
            "Too many VM function parameters or extensions",
        );
        return None;
    }
    let mut remaining = MAX_SCRIPT_BYTES - body.utf8_length(scope);
    let mut args = Vec::with_capacity(params.length() as usize);
    for index in 0..params.length() {
        let name = v8::Local::<v8::String>::try_from(params.get_index(scope, index)?).ok()?;
        if !valid_size(scope, name, remaining) {
            return None;
        }
        remaining -= name.utf8_length(scope);
        args.push(name);
    }
    let mut layers = Vec::with_capacity(extensions.length() as usize);
    for index in 0..extensions.length() {
        let layer = extensions.get_index(scope, index)?;
        if layer.is_proxy() {
            vm_error(
                scope,
                "ERR_INVALID_ARG_TYPE",
                "VM context extensions cannot be proxies",
            );
            return None;
        }
        layers.push(v8::Local::<v8::Object>::try_from(layer).ok()?);
    }
    let state = state(scope);
    let _frame = state.enter(scope, 0)?;
    let options = DisplayOptions::read(scope, options)?;
    let origin = origin(scope, &state, &options)?;
    let mut source = v8::script_compiler::Source::new(body, Some(&origin));
    {
        v8::tc_scope!(let tc, scope);
        let result = v8::script_compiler::compile_function(
            tc,
            &mut source,
            &args,
            &layers,
            v8::script_compiler::CompileOptions::NoCompileOptions,
            v8::script_compiler::NoCacheReason::NoReason,
        );
        if tc.has_caught() {
            if !tc.has_terminated()
                && options.enabled
                && let (Some(error), Some(message)) = (tc.exception(), tc.message())
            {
                annotate(
                    tc,
                    error,
                    message,
                    origin.resource_name(),
                    filename,
                    &options,
                );
            }
            tc.rethrow();
            return None;
        }
        if result.is_some() {
            return result.map(Into::into);
        }
    }
    let message = v8::String::new(scope, "Invalid VM function parameters or body")?;
    let exception = v8::Exception::syntax_error(scope, message);
    scope.throw_exception(exception);
    None
}
