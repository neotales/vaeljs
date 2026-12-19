// Copyright 2018-2026 the Deno authors. MIT license.
use crate::*;

#[repr(C)]
#[derive(Debug)]
pub(crate) struct CallbackInfo {
    pub(crate) env: *mut Env,
    pub(crate) cb: napi_callback,
    pub(crate) data: *mut c_void,
}

#[repr(C)]
#[derive(Debug)]
pub(crate) struct CallbackInfoScope {
    pub(crate) function_info: *const CallbackInfo,
    pub(crate) args: *const c_void,
}

impl CallbackInfo {
    #[inline]
    pub(crate) fn new_raw(env: *mut Env, cb: napi_callback, data: *mut c_void) -> *mut Self {
        let info = NonNull::from(Box::leak(Box::new(Self { env, cb, data })));
        info.as_ptr()
    }
}

/// Keeps a `CallbackInfo` box alive exactly as long as its V8 function (or
/// template): a weak finalizer removes and frees both boxes when the
/// function is collected, instead of retaining them until env shutdown
/// (NMOD-08). The `Weak` handle itself is stored here so the weak cell
/// stays registered; dropping this tracker unregisters the finalizer.
pub(super) struct CallbackTracker {
    pub(super) info: *mut CallbackInfo,
    #[allow(dead_code, reason = "keeps the weak cell registered")]
    weak: CallbackWeak,
}

#[allow(dead_code, reason = "keeps the weak cell registered")]
enum CallbackWeak {
    Value(v8::Weak<v8::Value>),
    Template(v8::Weak<v8::FunctionTemplate>),
}

/// Frees `info` and its tracker. Runs from V8's second-pass weak callback
/// (no JavaScript execution) or from env shutdown.
///
/// # Safety
///
/// `env`/`info` come from a live `CallbackTracker` created on the owner
/// thread; the tracker is removed from the env map before either box is
/// freed, so shutdown and GC can never free the same box twice.
unsafe fn reclaim(env: *mut Env, info: *mut CallbackInfo) {
    // SAFETY: see the function contract.
    let env_ref = unsafe { &mut *env };
    if let Some(tracker) = env_ref.callbacks.remove(&(info as usize)) {
        // Dropping the tracker drops its `Weak` cell registration.
        let tracker = unsafe { Box::from_raw(tracker.as_ptr()) };
        // SAFETY: tracker removal is the ownership proof for `info`;
        // gate the free inside `Some(tracker)` so a stale/shutdown
        // reclaim can never double-free (C1 defense-in-depth).
        drop(unsafe { Box::from_raw(tracker.info) });
    }
}

fn reclaim_weak(env: *mut Env, info: *mut CallbackInfo) -> Box<dyn FnOnce(&mut v8::Isolate)> {
    Box::new(move |_: &mut v8::Isolate| {
        // SAFETY: `env`/`info` were captured at creation; the weak callback
        // only fires after the target became unreachable, and `reclaim`
        // removes the tracker before freeing anything.
        unsafe { reclaim(env, info) };
    })
}

/// Registers `info` in `env.callbacks` and attaches the weak finalizer
/// that reclaims it when `target` (the created function) is collected.
/// `target` must be the handle backing the function's `CallbackInfo`
/// External data.
pub(super) fn track_callback<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    env: *mut Env,
    target: v8::Local<'s, v8::Value>,
    info: *mut CallbackInfo,
) {
    let global = v8::Global::new(scope, target);
    // SAFETY: function creation runs on the live isolate's owner thread.
    let isolate = unsafe { (&mut *env).isolate() };
    let weak = CallbackWeak::Value(v8::Weak::with_finalizer(
        isolate,
        &global,
        reclaim_weak(env, info),
    ));
    register_tracker(env, info, weak);
}

/// Template counterpart of [`track_callback`]: templates are not
/// `Value`s in the rusty_v8 type hierarchy, so the weak cell is typed
/// `FunctionTemplate` instead.
pub(super) fn track_callback_template<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    env: *mut Env,
    target: v8::Local<'s, v8::FunctionTemplate>,
    info: *mut CallbackInfo,
) {
    let global = v8::Global::new(scope, target);
    // SAFETY: function creation runs on the live isolate's owner thread.
    let isolate = unsafe { (&mut *env).isolate() };
    let weak = CallbackWeak::Template(v8::Weak::with_finalizer(
        isolate,
        &global,
        reclaim_weak(env, info),
    ));
    register_tracker(env, info, weak);
}

fn register_tracker(env: *mut Env, info: *mut CallbackInfo, weak: CallbackWeak) {
    let tracker = NonNull::from(Box::leak(Box::new(CallbackTracker { info, weak })));
    // SAFETY: caller runs on the owner thread with a live Env.
    unsafe { (&mut *env).callbacks.insert(info as usize, tracker) };
}

extern "C" fn call_fn(info: *const v8::FunctionCallbackInfo) {
    crate::util::ffi_guard(|| call_addon_fn(info));
}

fn call_addon_fn(info: *const v8::FunctionCallbackInfo) {
    // SAFETY: V8 invokes call_fn with a live callback descriptor for this call.
    let v8_callback_info = unsafe { &*info };
    let args = v8::FunctionCallbackArguments::from_function_callback_info(v8_callback_info);
    let mut rv = v8::ReturnValue::from_function_callback_info(v8_callback_info);
    // SAFETY: create_function guarantees that the data is a CallbackInfo external.
    let info_ptr: *mut CallbackInfo = unsafe {
        let external_value = v8::Local::<v8::External>::cast_unchecked(args.data());
        external_value.value() as _
    };

    // SAFETY: pointer from Box::into_raw.
    let info = unsafe { &*info_ptr };
    let mut callback_info_scope = CallbackInfoScope {
        function_info: info_ptr,
        args: &args as *const _ as *const c_void,
    };

    // SAFETY: calling user provided function pointer.
    let guard = unsafe { scopes::CallbackScopes::begin(info.env) };
    let value = unsafe {
        (info.cb)(
            info.env as napi_env,
            &mut callback_info_scope as *mut _ as *mut c_void,
        )
    };
    let balanced = guard.balanced();
    drop(guard);
    if let Some(exc) = unsafe { &mut *info.env }.last_exception.take() {
        v8::callback_scope!(unsafe scope, v8_callback_info);
        let exc = v8::Local::new(scope, exc);
        scope.throw_exception(exc);
        // Like Node, ignore the return value while an exception is pending.
        // Addons can return an invalid napi_value after throwing.
        return;
    }
    if balanced && let Some(value) = *value {
        rv.set(value);
    }
}

pub(crate) fn create_function<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    env: *mut Env,
    name: Option<v8::Local<v8::String>>,
    cb: napi_callback,
    data: *mut c_void,
) -> Option<v8::Local<'s, v8::Function>> {
    let info = CallbackInfo::new_raw(env, cb, data);
    let external = v8::External::new(scope, info as *mut _);
    let function = v8::Function::builder_raw(call_fn)
        .data(external.into())
        .build(scope)?;

    if let Some(v8str) = name {
        function.set_name(v8str);
    }

    track_callback(scope, env, function.into(), info);

    Some(function)
}

pub(crate) fn create_function_template<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    env: *mut Env,
    name: Option<v8::Local<v8::String>>,
    cb: napi_callback,
    cb_info: napi_callback_info,
) -> v8::Local<'s, v8::FunctionTemplate> {
    let info = CallbackInfo::new_raw(env, cb, cb_info);
    let external = v8::External::new(scope, info as *mut _);
    let function = v8::FunctionTemplate::builder_raw(call_fn)
        .data(external.into())
        .build(scope);

    if let Some(v8str) = name {
        function.set_class_name(v8str);
    }

    track_callback_template(scope, env, function, info);

    function
}
