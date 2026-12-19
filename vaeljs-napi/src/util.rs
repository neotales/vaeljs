// Copyright 2018-2026 the Deno authors. MIT license.
const INT_MAX: i32 = std::ffi::c_int::MAX;

use crate::*;
use deno_core::parking_lot::Mutex;
use std::sync::Arc;

/// FFI callers must never observe a Rust unwind. A Rust panic indicates an
/// internal invariant violation: don't continue with partially mutated V8 state.
pub(crate) fn ffi_guard<T>(call: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)) {
        Ok(value) => value,
        Err(_) => std::process::abort(),
    }
}

#[repr(transparent)]
pub(crate) struct SendPtr<T>(pub *const T);

impl<T> SendPtr<T> {
    // silly function to get around `clippy::redundant_locals`
    pub fn take(self) -> *const T {
        self.0
    }
}

// SAFETY: this transports an opaque address, never accesses the pointee.
unsafe impl<T> Send for SendPtr<T> {}
// SAFETY: sharing the address does not grant access to the pointee.
unsafe impl<T> Sync for SendPtr<T> {}

pub(crate) fn get_array_buffer_ptr(ab: v8::Local<v8::ArrayBuffer>) -> *mut c_void {
    match ab.data() {
        Some(p) => p.as_ptr(),
        None => std::ptr::null_mut(),
    }
}

struct BufferFinalizer {
    finalize_cb: Option<napi_finalize>,
    hint: SendPtr<c_void>,
    owner: SendPtr<Env>,
    queue: Arc<Mutex<BackingFinalizers>>,
    sender: V8CrossThreadTaskSpawner,
}

type BackingEntry = (napi_finalize, SendPtr<c_void>, SendPtr<c_void>);

#[derive(Default)]
pub(super) struct BackingFinalizers {
    closed: bool,
    ready: Vec<BackingEntry>,
}

pub(super) fn drain_backings(
    scope: &mut v8::PinScope,
    owner: *mut Env,
    queue: &Mutex<BackingFinalizers>,
    close: bool,
) {
    let ready = {
        let mut queue = queue.lock();
        queue.closed |= close;
        std::mem::take(&mut queue.ready)
    };
    for (callback, data, hint) in ready {
        owner_callback(scope, owner, || {
            // SAFETY: this dispatch took the sole ready entry, on its owner.
            unsafe { callback(owner.cast(), data.take().cast_mut(), hint.take().cast_mut()) };
        });
    }
}

pub(crate) extern "C" fn backing_store_deleter_callback(
    data: *mut c_void,
    _byte_length: usize,
    deleter_data: *mut c_void,
) {
    ffi_guard(|| {
        // SAFETY: V8 invokes the deleter once with our Box::into_raw token.
        let finalizer = unsafe { Box::<BufferFinalizer>::from_raw(deleter_data as _) };
        let Some(callback) = finalizer.finalize_cb else {
            return;
        };
        let mut queue = finalizer.queue.lock();
        if queue.closed {
            drop(queue);
            // SAFETY: V8 has released the data. A null Env tells the addon
            // that it must release the storage without accessing JS.
            unsafe { callback(ptr::null_mut(), data, finalizer.hint.take().cast_mut()) };
            return;
        }
        queue.ready.push((callback, SendPtr(data), finalizer.hint));
        let owner = finalizer.owner;
        let shared = finalizer.queue.clone();
        finalizer.sender.spawn(move |scope| {
            drain_backings(scope, owner.take().cast_mut(), &shared, false);
        });
    });
}

pub(crate) fn make_external_backing_store(
    env: *mut Env,
    data: *mut c_void,
    byte_length: usize,
    finalize_cb: Option<napi_finalize>,
    finalize_hint: *mut c_void,
) -> v8::UniqueRef<v8::BackingStore> {
    // SAFETY: this helper is called by owner-thread Node-API wrappers.
    let owner = unsafe { &*env };
    let finalizer = Box::new(BufferFinalizer {
        finalize_cb,
        hint: SendPtr(finalize_hint),
        owner: SendPtr(env),
        queue: owner.backings.clone(),
        sender: owner.async_work_sender.clone(),
    });

    // SAFETY: the addon transfers the buffer for this length until deleter.
    unsafe {
        v8::ArrayBuffer::new_backing_store_from_ptr(
            data,
            byte_length,
            backing_store_deleter_callback,
            Box::into_raw(finalizer) as _,
        )
    }
}

macro_rules! check_env {
    ($env: expr) => {{
        let env = $env;
        if env.is_null() {
            return napi_invalid_arg;
        }
        // SAFETY: Node-API callers must pass a live Env. The owner-thread guard
        // prevents worker callbacks from acquiring mutable access to V8 state.
        if unsafe { (*env).owner_thread } != std::thread::current().id() {
            return napi_cannot_run_js;
        }
        unsafe { &mut *env }
    }};
}

macro_rules! return_error_status_if_false {
    ($env: expr, $condition: expr, $status: ident) => {
        if !$condition {
            return Err($crate::util::napi_set_last_error($env, $status).into());
        }
    };
}

macro_rules! return_status_if_false {
    ($env: expr, $condition: expr, $status: ident) => {
        if !$condition {
            return $crate::util::napi_set_last_error($env, $status);
        }
    };
}

pub(crate) unsafe fn check_new_from_utf8_len<'s>(
    env: *mut Env,
    str_: *const c_char,
    len: usize,
) -> Result<v8::Local<'s, v8::String>, napi_status> {
    let env = unsafe { &mut *env };
    return_error_status_if_false!(
        env,
        (len == NAPI_AUTO_LENGTH) || len <= INT_MAX as _,
        napi_invalid_arg
    );
    return_error_status_if_false!(env, !str_.is_null(), napi_invalid_arg);
    let string = if len == NAPI_AUTO_LENGTH {
        unsafe { std::ffi::CStr::from_ptr(str_ as *const _) }.to_bytes()
    } else {
        unsafe { std::slice::from_raw_parts(str_ as *const _, len) }
    };
    let result = {
        let env = unsafe { &mut *(env as *mut Env) };
        v8::callback_scope!(unsafe scope, env.context());
        v8::String::new_from_utf8(scope, string, v8::NewStringType::Internalized)
    };
    return_error_status_if_false!(env, result.is_some(), napi_generic_failure);
    Ok(result.unwrap())
}

#[inline]
pub(crate) unsafe fn check_new_from_utf8<'s>(
    env: *mut Env,
    str_: *const c_char,
) -> Result<v8::Local<'s, v8::String>, napi_status> {
    unsafe { check_new_from_utf8_len(env, str_, NAPI_AUTO_LENGTH) }
}

/// Rejects a caller-supplied element count that could not form a Rust slice
/// (`count * size_of::<T>()` must not exceed `isize::MAX`).
#[inline]
pub(crate) fn bounded_len<T>(count: usize) -> Result<usize, napi_status> {
    if count > isize::MAX as usize / std::mem::size_of::<T>().max(1) {
        Err(napi_invalid_arg)
    } else {
        Ok(count)
    }
}

/// Copies `argc` `napi_value` elements into non-null V8 handles.
///
/// `napi_value` is nullable but `v8::Local` is not; transmuting the raw array
/// to `&[v8::Local]` lets a NULL element reach V8 as an invalid handle. A NULL
/// element is rejected with `napi_invalid_arg` instead.
///
/// # Safety
///
/// `argv` must point to `argc` readable `napi_value` slots (or be null when
/// `argc == 0`).
pub(crate) unsafe fn argv_values<'s>(
    argv: *const napi_value<'s>,
    argc: usize,
) -> Result<Vec<v8::Local<'s, v8::Value>>, napi_status> {
    if argc == 0 {
        return Ok(Vec::new());
    }
    if argv.is_null() {
        return Err(napi_invalid_arg);
    }
    bounded_len::<napi_value<'s>>(argc)?;
    let mut values = Vec::with_capacity(argc);
    for index in 0..argc {
        let value = unsafe { *argv.add(index) };
        let Some(value) = *value else {
            return Err(napi_invalid_arg);
        };
        values.push(value);
    }
    Ok(values)
}

pub(crate) unsafe fn v8_name_from_property_descriptor<'s>(
    env: *mut Env,
    p: &'s napi_property_descriptor,
) -> Result<v8::Local<'s, v8::Name>, napi_status> {
    if !p.utf8name.is_null() {
        unsafe { check_new_from_utf8(env, p.utf8name).map(|v| v.into()) }
    } else {
        match *p.name {
            Some(v) => match v.try_into() {
                Ok(name) => Ok(name),
                Err(_) => Err(napi_name_expected),
            },
            None => Err(napi_name_expected),
        }
    }
}

pub(crate) fn napi_clear_last_error(env: *mut Env) -> napi_status {
    let env = unsafe { &mut *env };
    env.last_error.error_code.set(napi_ok);
    env.last_error.engine_error_code = 0;
    env.last_error.engine_reserved = std::ptr::null_mut();
    env.last_error.error_message = std::ptr::null_mut();
    napi_ok
}

pub(crate) fn napi_set_last_error(env: *const Env, error_code: napi_status) -> napi_status {
    let env = unsafe { &*env };
    env.last_error.error_code.set(error_code);
    error_code
}

/// Entry points that must still run while `env.last_exception` is set.
///
/// These inspect, replace, throw, or tear down pending-exception state. All
/// other `*mut Env` wrappers fail fast with `napi_pending_exception` instead of
/// running JS coercion or hooks that could overwrite the recorded exception.
pub(crate) fn napi_allows_pending_exception(name: &str) -> bool {
    matches!(
        name,
        "napi_get_last_error_info"
            | "napi_is_exception_pending"
            | "napi_get_and_clear_last_exception"
            | "napi_throw"
            | "napi_throw_error"
            | "napi_throw_type_error"
            | "napi_throw_range_error"
            | "napi_close_handle_scope"
            | "napi_close_escapable_handle_scope"
            | "napi_close_callback_scope"
            | "napi_async_destroy"
            | "napi_delete_reference"
            | "napi_reference_unref"
            | "napi_remove_env_cleanup_hook"
    )
}

/// `napi_get_last_error_info` reports the previous status, so its entry must
/// not reset the stored error before the body reads it.
pub(crate) fn napi_preserves_last_error(name: &str) -> bool {
    name == "napi_get_last_error_info"
}

macro_rules! status_call {
    ($call: expr) => {
        let status = $call;
        if status != napi_ok {
            return status;
        }
    };
}

pub trait Nullable {
    fn is_null(&self) -> bool;
}

impl<T> Nullable for *mut T {
    fn is_null(&self) -> bool {
        (*self).is_null()
    }
}

impl<T> Nullable for *const T {
    fn is_null(&self) -> bool {
        (*self).is_null()
    }
}

impl<T> Nullable for Option<T> {
    fn is_null(&self) -> bool {
        self.is_none()
    }
}

impl Nullable for napi_value<'_> {
    fn is_null(&self) -> bool {
        self.is_none()
    }
}

macro_rules! check_arg {
    ($env: expr, $ptr: expr) => {
        return_status_if_false!(
            $env,
            !$crate::util::Nullable::is_null(&$ptr),
            napi_invalid_arg
        );
    };
}

/// Entry wrapper for pure scalar/type-query APIs that never execute
/// JavaScript and never create V8 handles: no `CallbackScope`/`TryCatch`
/// is allocated (NMOD-18). The pending-exception gate, last-error clear,
/// owner-thread check, and `ffi_guard` are identical to [`napi_wrap`];
/// bodies must stay free of JS execution and handle creation, or they
/// belong in `napi_wrap!` instead.
macro_rules! napi_wrap_bare {
  ( $( # [ $attr:meta ] )* $vis:vis fn $name:ident ( $env:ident : *mut Env $( , $ident:ident : $ty:ty )* $(,)? ) -> napi_status $body:block ) => {
    const _: () = $crate::export_manifest::$name;
    $( # [ $attr ] )*
    #[unsafe(no_mangle)]
    pub(super) unsafe extern "C" fn $name ( $env : *mut Env , $( $ident : $ty ),* ) -> napi_status {
      $crate::util::ffi_guard(|| {
      let env_ptr = $env;
      if env_ptr.is_null() {
        return napi_invalid_arg;
      }
      // SAFETY: same owner-thread invariant as the scoped wrappers.
      if unsafe { (*env_ptr).owner_thread } != std::thread::current().id() {
        return napi_cannot_run_js;
      }
      if !$crate::util::napi_allows_pending_exception(stringify!($name))
        && unsafe { (*env_ptr).last_exception.is_some() }
      {
        return $crate::util::napi_set_last_error(env_ptr, napi_pending_exception);
      }
      if !$crate::util::napi_preserves_last_error(stringify!($name)) {
        $crate::util::napi_clear_last_error(env_ptr);
      }

      #[inline(always)]
      fn inner ( $env : *mut Env , $( $ident : $ty ),* ) -> napi_status $body

      let result = inner( env_ptr, $( $ident ),* );

      if result != napi_ok {
        return $crate::util::napi_set_last_error(env_ptr, result);
      }

      result
      })
    }
  };
}

macro_rules! napi_wrap {
  ( $( # [ $attr:meta ] )* $vis:vis fn $name:ident $( < $( $x:lifetime ),* > )? ( $env:ident : & $( $lt:lifetime )? mut Env $( , $ident:ident : $ty:ty )* $(,)? ) -> napi_status $body:block ) => {
    const _: () = $crate::export_manifest::$name;
    $( # [ $attr ] )*
    #[unsafe(no_mangle)]
    pub(super) unsafe extern "C" fn $name $( < $( $x ),* > )? ( env_ptr : *mut Env , $( $ident : $ty ),* ) -> napi_status {
      $crate::util::ffi_guard(|| {
      let env: & $( $lt )? mut Env = check_env!(env_ptr);

      if env.last_exception.is_some() {
        return napi_pending_exception;
      }

      $crate::util::napi_clear_last_error(env);

      let scope_env = unsafe { &mut *env_ptr };
      deno_core::v8::callback_scope!(unsafe scope, scope_env.context());
      deno_core::v8::tc_scope!(try_catch, scope);

      #[inline(always)]
      fn inner $( < $( $x ),* > )? ( $env: & $( $lt )? mut Env , $( $ident : $ty ),* ) -> napi_status $body

      #[cfg(debug_assertions)]
      log::trace!("NAPI ENTER: {}", stringify!($name));

      let result = inner( env, $( $ident ),* );

      #[cfg(debug_assertions)]
      log::trace!("NAPI EXIT: {} {}", stringify!($name), result);

      if let Some(exception) = try_catch.exception() {
        let env = unsafe { &mut *env_ptr };
        let global = v8::Global::new(env.isolate(), exception);
        env.last_exception = Some(global);
        return $crate::util::napi_set_last_error(env_ptr, napi_pending_exception);
      }

      if result != napi_ok {
        return $crate::util::napi_set_last_error(env_ptr, result);
      }

      return result;
      })
    }
  };

  ( $( # [ $attr:meta ] )* $vis:vis fn $name:ident $( < $( $x:lifetime ),* > )? ( $env:ident : *mut Env $( , $ident:ident : $ty:ty )* $(,)? ) -> napi_status $body:block ) => {
    const _: () = $crate::export_manifest::$name;
    $( # [ $attr ] )*
    #[unsafe(no_mangle)]
    pub(super) unsafe extern "C" fn $name $( < $( $x ),* > )? ( $env : *mut Env , $( $ident : $ty ),* ) -> napi_status {
      $crate::util::ffi_guard(|| {
      let env_ptr = $env;
      if env_ptr.is_null() {
        return napi_invalid_arg;
      }
      // SAFETY: Node-API callers pass a live Env on its owner thread. A single
      // non-owning read keeps worker callbacks from mutating V8 state.
      if unsafe { (*env_ptr).owner_thread } != std::thread::current().id() {
        return napi_cannot_run_js;
      }
      // JS-coercing entry points must not run (and overwrite the recorded
      // exception) while an exception is pending. Exception inspection,
      // throwing, and teardown functions stay callable.
      if !$crate::util::napi_allows_pending_exception(stringify!($name))
        && unsafe { (*env_ptr).last_exception.is_some() }
      {
        return $crate::util::napi_set_last_error(env_ptr, napi_pending_exception);
      }
      // Do not reset the status that `napi_get_last_error_info` is about to
      // report; every other entry point clears it before running.
      if !$crate::util::napi_preserves_last_error(stringify!($name)) {
        $crate::util::napi_clear_last_error(env_ptr);
      }

      let scope_env = unsafe { &mut *env_ptr };
      deno_core::v8::callback_scope!(unsafe scope, scope_env.context());
      deno_core::v8::tc_scope!(try_catch, scope);

      #[inline(always)]
      fn inner $( < $( $x ),* > )? ( $env : *mut Env , $( $ident : $ty ),* ) -> napi_status $body

      #[cfg(debug_assertions)]
      log::trace!("NAPI ENTER: {}", stringify!($name));

      let result = inner( env_ptr, $( $ident ),* );

      #[cfg(debug_assertions)]
      log::trace!("NAPI EXIT: {} {}", stringify!($name), result);

      if let Some(exception) = try_catch.exception() {
        let env = unsafe { &mut *env_ptr };
        let global = v8::Global::new(env.isolate(), exception);
        env.last_exception = Some(global);
        return $crate::util::napi_set_last_error(env_ptr, napi_pending_exception);
      }

      if result != napi_ok {
        return $crate::util::napi_set_last_error(env_ptr, result);
      }

      return result;
      })
    }
  };

  ( $( # [ $attr:meta ] )* $vis:vis fn $name:ident $( < $( $x:lifetime ),* > )? ( $( $ident:ident : $ty:ty ),* $(,)? ) -> napi_status $body:block ) => {
    const _: () = $crate::export_manifest::$name;
    $( # [ $attr ] )*
    #[unsafe(no_mangle)]
    pub(super) unsafe extern "C" fn $name $( < $( $x ),* > )? ( $( $ident : $ty ),* ) -> napi_status {
      $crate::util::ffi_guard(|| {
      #[inline(always)]
      fn inner $( < $( $x ),* > )? ( $( $ident : $ty ),* ) -> napi_status $body

      #[cfg(debug_assertions)]
      log::trace!("NAPI ENTER: {}", stringify!($name));

      let result = inner( $( $ident ),* );

      #[cfg(debug_assertions)]
      log::trace!("NAPI EXIT: {} {}", stringify!($name), result);

      result
      })
    }
  };
  ($vis:vis fn $name:ident ( $( $ident:ident : $ty:ty ),* $(,)? ) -> () $body:block) => {
    const _: () = $crate::export_manifest::$name;
    #[unsafe(no_mangle)]
    pub(super) unsafe extern "C" fn $name($( $ident : $ty ),*) {
      fn inner($( $ident : $ty ),*) $body
      $crate::util::ffi_guard(|| inner($( $ident ),*))
    }
  };
}
