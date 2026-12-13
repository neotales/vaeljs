use crate::{util::SendPtr, *};
use deno_core::parking_lot::{Condvar, Mutex};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering::SeqCst},
};

const IDLE: u8 = 0;
const QUEUED: u8 = 1;
const RUNNING: u8 = 2;
const CANCELLED: u8 = 3;
const DONE: u8 = 4;
const MAX_WORK: usize = 256;

pub(super) struct Work {
    state: Arc<AtomicU8>,
    execute: napi_async_execute_callback,
    complete: Option<napi_async_complete_callback>,
    data: *mut c_void,
    _resource: Option<v8::Global<v8::Object>>,
}

/// Keeps borrowed C data and Env live until all worker-thread invocations
/// have returned. No V8 handles are accessed on those threads.
#[derive(Default)]
pub(super) struct Workers {
    state: Mutex<(bool, usize)>,
    idle: Condvar,
}

/// Decrements the active-worker count even if `execute` unwinds. Without this
/// guard a panicking addon would leave `active` non-zero and deadlock
/// [`Workers::shutdown`] forever.
struct ActiveGuard<'a>(&'a Workers);

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.state.lock().1 -= 1;
        self.0.idle.notify_all();
    }
}

impl Workers {
    fn run(&self, execute: impl FnOnce()) {
        {
            let mut state = self.state.lock();
            if state.0 {
                return;
            }
            state.1 += 1;
        }
        let _active = ActiveGuard(self);
        execute();
    }

    pub(super) fn shutdown(&self) {
        let mut state = self.state.lock();
        state.0 = true;
        while state.1 != 0 {
            self.idle.wait(&mut state);
        }
    }
}

napi_wrap! {
fn napi_create_async_work(
    env: &mut Env,
    resource: napi_value,
    name: napi_value,
    execute: Option<napi_async_execute_callback>,
    complete: Option<napi_async_complete_callback>,
    data: *mut c_void,
    result: *mut napi_async_work,
) -> napi_status {
    check_arg!(env, result);
    check_arg!(env, name);
    let Some(execute) = execute else { return napi_invalid_arg };
    if env.closing {
        return napi_closing;
    }
    if env.work.len() >= MAX_WORK {
        return napi_queue_full;
    }
    let resource = {
        v8::callback_scope!(unsafe scope, env.context());
        let Some(_name) = name.unwrap().to_string(scope) else { return napi_string_expected };
        match *resource {
            Some(value) => {
                let Some(object) = value.to_object(scope) else { return napi_object_expected };
                Some(v8::Global::new(scope, object))
            }
            None => None,
        }
    };
    let Some(id) = env.next_handle() else { return napi_generic_failure };
    env.work.insert(id, Work {
        state: Arc::new(AtomicU8::new(IDLE)),
        execute,
        complete,
        data,
        _resource: resource,
    });
    // SAFETY: the ABI requires a writable output pointer; tokens are not dereferenced.
    unsafe { *result = ptr::without_provenance_mut(id) };
    napi_ok
}
}

napi_wrap! {
fn napi_delete_async_work(env: &mut Env, work: napi_async_work) -> napi_status {
    let id = work.addr();
    let Some(work) = env.work.get(&id) else { return napi_invalid_arg };
    if work.state.load(SeqCst) != IDLE {
        return napi_generic_failure;
    }
    env.work.remove(&id);
    napi_ok
}
}

napi_wrap! {
fn napi_cancel_async_work(env: &mut Env, work: napi_async_work) -> napi_status {
    let Some(work) = env.work.get(&work.addr()) else { return napi_invalid_arg };
    if work.state.compare_exchange(QUEUED, CANCELLED, SeqCst, SeqCst).is_ok() {
        napi_ok
    } else {
        napi_generic_failure
    }
}
}

napi_wrap! {
fn napi_queue_async_work(env: &mut Env, work: napi_async_work) -> napi_status {
    if env.closing {
        return napi_closing;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return napi_generic_failure;
    };
    let id = work.addr();
    let Some(work) = env.work.get(&id) else { return napi_invalid_arg };
    if work.state.compare_exchange(IDLE, QUEUED, SeqCst, SeqCst).is_err() {
        return napi_generic_failure;
    }
    let state = work.state.clone();
    let execute = work.execute;
    let data = SendPtr(work.data);
    let workers = env.workers.clone();
    let owner = SendPtr(env as *mut Env);
    let sender = env.async_work_sender.clone();
    env.external_ops_tracker.ref_op();
    runtime.spawn_blocking(move || {
        workers.run(|| {
            if state.compare_exchange(QUEUED, RUNNING, SeqCst, SeqCst).is_ok() {
                // SAFETY: the Workers barrier prevents disposal while execute
                // runs; execute must not access JS or owner-thread APIs.
                unsafe { execute(owner.0.cast_mut().cast(), data.take().cast_mut()) };
                state.store(DONE, SeqCst);
            }
            sender.spawn(move |scope| {
                // SAFETY: a spawner callback can run only on the original,
                // still-live isolate. Shutdown does not poll its event loop.
                unsafe { finish(scope, owner.take().cast_mut(), id) };
            });
        });
    });
    napi_ok
}
}

/// # Safety
/// Called only with the owning isolate entered and `owner` live.
unsafe fn finish(scope: &mut v8::PinScope, owner: *mut Env, id: usize) {
    // SAFETY: required by the caller; the borrow ends before reentering C.
    let env = unsafe { &mut *owner };
    let Some(work) = env.work.get(&id) else {
        return;
    };
    let complete = work.complete;
    let data = work.data;
    let prior = work.state.swap(IDLE, SeqCst);
    if prior == IDLE {
        return;
    }
    env.external_ops_tracker.unref_op();
    if let Some(complete) = complete {
        let status = if prior == DONE {
            napi_ok
        } else {
            napi_cancelled
        };
        owner_callback(scope, owner, || {
            // SAFETY: matched execute/completion registration, on its owner.
            unsafe { complete(owner.cast(), status, data) };
        });
    }
}

/// # Safety
/// Owner thread only, after `Workers::shutdown` and before Env disposal.
pub(super) unsafe fn finish_all(scope: &mut v8::PinScope, owner: *mut Env) {
    // SAFETY: required by caller. Copy IDs so callbacks can delete their work.
    let ids: Vec<_> = unsafe { &*owner }.work.keys().copied().collect();
    for id in ids {
        // SAFETY: all resources are still live, with no worker executing.
        unsafe { finish(scope, owner, id) };
    }
}
