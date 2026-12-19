//! Split the producer token (Send, no V8 handles) from isolate-owned state.
use crate::{util::SendPtr, *};
use deno_core::parking_lot::{Condvar, Mutex};
use std::{
    collections::VecDeque,
    sync::Arc,
    thread::{self, ThreadId},
};

const MAX_FUNCTIONS: usize = 256;
// Node's unlimited mode is intentionally bounded in this prototype.
const MAX_QUEUE: usize = 4096;

struct Queue {
    state: Mutex<Pending>,
    space: Condvar,
    limit: usize,
    owner: SendPtr<Env>,
    owner_thread: ThreadId,
    sender: Mutex<V8CrossThreadTaskSpawner>,
    context: SendPtr<c_void>,
}

struct Pending {
    items: VecDeque<SendPtr<c_void>>,
    producers: usize,
    scheduled: bool,
    abort: bool,
    disposed: bool,
}

impl Queue {
    fn schedule(&self, state: &mut Pending) {
        if state.scheduled || state.disposed {
            return;
        }
        state.scheduled = true;
        let id = ptr::from_ref(self).addr();
        let owner = SendPtr(self.owner.0);
        self.sender.lock().spawn(move |scope| {
            // SAFETY: this task runs only on the original, live isolate.
            unsafe { drain(scope, owner.take().cast_mut(), id) };
        });
    }
}

pub(super) struct Function {
    queue: Arc<Queue>,
    js: Option<v8::Global<v8::Function>>,
    callback: Option<napi_threadsafe_function_call_js>,
    finalize: Option<napi_finalize>,
    data: *mut c_void,
    referenced: bool,
    /// The raw `Arc::into_raw` producer token handed to the addon. The
    /// last `napi_release_threadsafe_function` (producers `1 -> 0`)
    /// consumes it. The terminal drain must NEVER consume it while
    /// producers are still live: those producer threads own the token's
    /// strong count until their final release, so dropping it here
    /// would be a double-free / use-after-free when a producer wakes
    /// from `napi_closing` and releases. If an addon abandons a TSFN
    /// with producers > 0, only the small `Queue` struct (not the V8
    /// handles / JS function, which `drain` clears under lock by
    /// removing this entry) remains allocated until process exit.
    producer_token: *const Queue,
}

napi_wrap! {
#[allow(clippy::too_many_arguments)]
fn napi_create_threadsafe_function(
    env: &mut Env,
    function: napi_value,
    _resource: napi_value,
    name: napi_value,
    max_queue_size: usize,
    initial_thread_count: usize,
    finalize_data: *mut c_void,
    finalize: Option<napi_finalize>,
    context: *mut c_void,
    callback: Option<napi_threadsafe_function_call_js>,
    result: *mut napi_threadsafe_function,
) -> napi_status {
    check_arg!(env, result);
    check_arg!(env, name);
    if initial_thread_count == 0 || (function.is_none() && callback.is_none()) {
        return napi_invalid_arg;
    }
    if env.closing {
        return napi_closing;
    }
    if env.tsfns.len() >= MAX_FUNCTIONS || max_queue_size > MAX_QUEUE {
        return napi_queue_full;
    }
    let js = match *function {
        Some(value) => {
            let Ok(function) = v8::Local::<v8::Function>::try_from(value) else {
                return napi_function_expected;
            };
            Some(v8::Global::new(env.isolate(), function))
        }
        None => None,
    };
    let queue = Arc::new(Queue {
        state: Mutex::new(Pending {
            items: VecDeque::new(),
            producers: initial_thread_count,
            scheduled: false,
            abort: false,
            disposed: false,
        }),
        space: Condvar::new(),
        limit: if max_queue_size == 0 { MAX_QUEUE } else { max_queue_size },
        owner: SendPtr(env as *mut Env),
        owner_thread: thread::current().id(),
        sender: Mutex::new(env.async_work_sender.clone()),
        context: SendPtr(context),
    });
    let token = Arc::into_raw(queue.clone());
    env.external_ops_tracker.ref_op();
    env.tsfns.insert(token.addr(), Function {
        queue, js, callback, finalize, data: finalize_data, referenced: true,
        producer_token: token,
    });
    // SAFETY: the C caller supplies a writable output pointer. This strong
    // count represents all producer references and is released by the last.
    unsafe { *result = token.cast_mut().cast() };
    napi_ok
}
}

napi_wrap! {
fn napi_call_threadsafe_function(
    token: napi_threadsafe_function,
    data: *mut c_void,
    mode: napi_threadsafe_function_call_mode,
) -> napi_status {
    // SAFETY: a caller must hold a producer reference during this call.
    let Some(queue) = (unsafe { token.cast::<Queue>().as_ref() }) else { return napi_invalid_arg };
    let mut state = queue.state.lock();
    loop {
        if state.disposed || state.abort || state.producers == 0 {
            return napi_closing;
        }
        if state.items.len() < queue.limit {
            break;
        }
        if mode != napi_tsfn_blocking {
            return napi_queue_full;
        }
        if thread::current().id() == queue.owner_thread {
            return napi_would_deadlock;
        }
        queue.space.wait(&mut state);
    }
    state.items.push_back(SendPtr(data));
    queue.schedule(&mut state);
    napi_ok
}
}

napi_wrap! {
fn napi_acquire_threadsafe_function(token: napi_threadsafe_function) -> napi_status {
    // SAFETY: caller acquires while another producer or the owner lends token.
    let Some(queue) = (unsafe { token.cast::<Queue>().as_ref() }) else { return napi_invalid_arg };
    let mut state = queue.state.lock();
    if state.abort || state.disposed || state.producers == 0 {
        return napi_closing;
    }
    let Some(count) = state.producers.checked_add(1) else { return napi_generic_failure };
    state.producers = count;
    napi_ok
}
}

napi_wrap! {
fn napi_release_threadsafe_function(
    token: napi_threadsafe_function,
    mode: napi_threadsafe_function_release_mode,
) -> napi_status {
    let raw = token.cast::<Queue>();
    // SAFETY: caller holds a producer reference until this call releases it.
    let Some(queue) = (unsafe { raw.as_ref() }) else { return napi_invalid_arg };
    let last = {
        let mut state = queue.state.lock();
        if state.producers == 0 {
            return napi_invalid_arg;
        }
        state.producers -= 1;
        if mode == napi_tsfn_abort {
            state.abort = true;
        }
        queue.space.notify_all();
        queue.schedule(&mut state);
        state.producers == 0
    };
    if last {
        // SAFETY: exactly one producer can consume the raw Arc count.
        unsafe { drop(Arc::from_raw(raw)) };
    }
    napi_ok
}
}

napi_wrap! {
fn napi_get_threadsafe_function_context(
    token: napi_threadsafe_function,
    result: *mut *mut c_void,
) -> napi_status {
    // SAFETY: caller must hold a producer reference.
    let Some(queue) = (unsafe { token.cast::<Queue>().as_ref() }) else { return napi_invalid_arg };
    if result.is_null() { return napi_invalid_arg; }
    // SAFETY: Node-API requires a writable out-pointer.
    unsafe { *result = queue.context.0.cast_mut() };
    napi_ok
}
}

fn set_reference(env: &mut Env, token: napi_threadsafe_function, referenced: bool) -> napi_status {
    let Some(function) = env.tsfns.get_mut(&token.addr()) else {
        return napi_invalid_arg;
    };
    if function.referenced != referenced {
        function.referenced = referenced;
        if referenced {
            env.external_ops_tracker.ref_op();
        } else {
            env.external_ops_tracker.unref_op();
        }
    }
    napi_ok
}

napi_wrap! {
fn napi_ref_threadsafe_function(env: &mut Env, token: napi_threadsafe_function) -> napi_status {
    set_reference(env, token, true)
}
}

napi_wrap! {
fn napi_unref_threadsafe_function(env: &mut Env, token: napi_threadsafe_function) -> napi_status {
    set_reference(env, token, false)
}
}

/// # Safety
/// Owner thread, during a V8 scope with the Env live.
unsafe fn drain(scope: &mut v8::PinScope, owner: *mut Env, id: usize) {
    // SAFETY: required by caller; do not keep a Rust borrow across C/JS calls.
    let env = unsafe { &mut *owner };
    let Some(function) = env.tsfns.get(&id) else {
        return;
    };
    let queue = function.queue.clone();
    let callback = function.callback;
    let js = function.js.as_ref().map(|f| v8::Local::new(scope, f));
    let (batch, terminal) = {
        let mut state = queue.state.lock();
        state.scheduled = false;
        let items = std::mem::take(&mut state.items);
        let terminal = state.producers == 0 || state.disposed;
        queue.space.notify_all();
        (items, terminal)
    };
    let context = queue.context.0.cast_mut();
    for data in batch {
        let aborted = {
            let state = queue.state.lock();
            state.abort || state.disposed
        };
        if aborted {
            if let Some(callback) = callback {
                // SAFETY: null Env and JS callback instruct the addon to
                // dispose its queued data without using the engine.
                unsafe {
                    callback(
                        ptr::null_mut(),
                        None::<v8::Local<v8::Value>>.into(),
                        context,
                        data.take().cast_mut(),
                    )
                };
            }
            continue;
        }
        if let Some(callback) = callback {
            owner_callback(scope, owner, || {
                // SAFETY: this is the callback supplied to creation, on its owner.
                unsafe { callback(owner.cast(), js.into(), context, data.take().cast_mut()) };
            });
        } else if let Some(js) = js {
            v8::tc_scope!(tc, scope);
            let recv = v8::undefined(tc).into();
            let _ = js.call(tc, recv, &[]);
            if tc.has_caught() {
                log::error!("Uncaught exception in native threadsafe callback");
            }
        }
    }
    if terminal {
        // SAFETY: owner is still live and no borrow survived dispatch.
        let env = unsafe { &mut *owner };
        let Some(function) = env.tsfns.remove(&id) else {
            return;
        };
        if function.referenced {
            env.external_ops_tracker.unref_op();
        }
        if let Some(finalize) = function.finalize {
            owner_callback(scope, owner, || {
                // SAFETY: exactly one removal owns the finalizer.
                unsafe { finalize(owner.cast(), function.data, context) };
            });
        }
        // Do NOT consume/drop the producer token here while producers
        // are live (C1): live producer threads own that raw `Arc`
        // strong count until the final `napi_release_threadsafe_function`
        // decrements producers `1 -> 0`, which is the single consumer
        // preventing both double-free and UAF when an addon thread wakes
        // from `napi_closing` and calls release. When producers already
        // reached zero, that final release consumed the token. If an
        // addon genuinely abandons a TSFN with producers > 0 without
        // ever releasing it, only the small `Queue` struct remains
        // allocated until process exit (its V8 handles / JS function
        // were cleared above by removing this `Function` entry under
        // lock) -- zero UB, zero UAF, zero double-free (NMOD-19).
        let _producer_token = function.producer_token;
    }
}

/// # Safety
/// Owner thread, before waiting for async execute callbacks to complete.
pub(super) unsafe fn close_producers(owner: *mut Env) {
    // SAFETY: required by caller.
    for function in unsafe { &*owner }.tsfns.values() {
        let mut state = function.queue.state.lock();
        state.disposed = true;
        function.queue.space.notify_all();
    }
}

/// # Safety
/// Owner thread, after closing producers, with the V8 isolate entered.
pub(super) unsafe fn finish_all(scope: &mut v8::PinScope, owner: *mut Env) {
    // SAFETY: required by caller.
    let ids: Vec<_> = unsafe { &*owner }.tsfns.keys().copied().collect();
    for id in ids {
        // SAFETY: closed queues cannot admit new calls.
        unsafe { drain(scope, owner, id) };
    }
}
