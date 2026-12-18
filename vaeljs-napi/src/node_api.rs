// Copyright 2018-2026 the Deno authors. MIT license.

#![deny(unsafe_op_in_unsafe_fn)]

use super::util::get_array_buffer_ptr;
use super::util::make_external_backing_store;
use super::util::napi_clear_last_error;
use super::util::napi_set_last_error;
use crate::*;

napi_wrap! {
fn napi_module_register(module: *const NapiModule) -> () {
  REGISTRATION.with(|slot| match slot.get() {
    Registration::Inactive => {}
    Registration::Empty => {
      // SAFETY: the addon passes a readable ABI descriptor for this call.
      // Copy only the registration function; don't retain its descriptor.
      let entry = unsafe { module.as_ref() }
        .filter(|module| module.nm_version == NAPI_MODULE_VERSION)
        .and_then(|module| module.nm_register_func);
      slot.set(entry.map_or(Registration::Invalid, Registration::Addon));
    }
    _ => slot.set(Registration::Invalid),
  });
}
}

napi_wrap! {
fn napi_add_env_cleanup_hook(
  env: *mut Env,
  fun: Option<napi_cleanup_hook>,
  arg: *mut c_void,
) -> napi_status {
  let env = check_env!(env);
  check_arg!(env, fun);

  let fun = fun.unwrap();

  env.add_cleanup_hook(fun, arg)
}
}

napi_wrap! {
fn napi_remove_env_cleanup_hook(
  env: *mut Env,
  fun: Option<napi_cleanup_hook>,
  arg: *mut c_void,
) -> napi_status {
  let env = check_env!(env);
  check_arg!(env, fun);

  let fun = fun.unwrap();

  env.remove_cleanup_hook(fun, arg)
}
}

napi_wrap! {
fn napi_fatal_exception(env: &mut Env, err: napi_value) -> napi_status {
  check_arg!(env, err);

  v8::callback_scope!(unsafe scope, env.context());

  let report_error = v8::Local::new(scope, &env.report_error);

  let this = v8::undefined(scope);
  if report_error
    .call(scope, this.into(), &[err.unwrap()])
    .is_none()
  {
    return napi_generic_failure;
  }

  napi_ok
}
}

napi_wrap! {
fn napi_fatal_error(
  _location: *const c_char,
  _location_len: usize,
  _message: *const c_char,
  _message_len: usize,
) -> () {
  log::error!("Native addon invoked napi_fatal_error");
  std::process::abort();
}
}

/// Internal state for an open callback scope. Stores the async_id so
/// that napi_close_callback_scope can emit the async_hooks after event.
///
/// Unlike Node.js's `CallbackScope` which manages InternalCallbackScope
/// state, we only need to track async hooks here. We intentionally do
/// NOT create a V8 HandleScope -- doing so would invalidate any
/// napi_value handles created between open and close (since they'd be
/// allocated in the scope's handle table and freed on drop).
pub(super) struct NapiCallbackScope {
    async_id: i64,
}

napi_wrap! {
fn napi_open_callback_scope(
  env: *mut Env,
  _resource_object: napi_value,
  context: napi_async_context,
  result: *mut napi_callback_scope,
) -> napi_status {
  let env = check_env!(env);
  check_arg!(env, result);

  let async_id = if !context.is_null() {
    let ctx = unsafe { &*(context as *const NapiAsyncContext) };
    ctx.async_id
  } else {
    0
  };

  // Emit before hook
  if async_id > 0 {
    v8::callback_scope!(unsafe scope, env.context());
    let before_fn = v8::Local::new(scope, &env.async_hooks_before);
    let undef = v8::undefined(scope).into();
    let id_val = v8::Number::new(scope, async_id as f64).into();
    let _ = before_fn.call(scope, undef, &[id_val]);
  }

  let cb_scope = Box::into_raw(Box::new(NapiCallbackScope { async_id }));
  env.callback_scope_boxes.push(cb_scope as usize);
  unsafe { *result = cb_scope as napi_callback_scope }
  env.open_callback_scopes += 1;
  napi_clear_last_error(env)
}
}

napi_wrap! {
fn napi_close_callback_scope(
  env: *mut Env,
  scope: napi_callback_scope,
) -> napi_status {
  let env = check_env!(env);
  check_arg!(env, scope);
  if env.open_callback_scopes == 0 {
    return napi_set_last_error(env, napi_callback_scope_mismatch);
  }

  let address = scope as usize;
  let Some(position) = env
    .callback_scope_boxes
    .iter()
    .rposition(|tracked| *tracked == address)
  else {
    return napi_set_last_error(env, napi_invalid_arg);
  };
  env.callback_scope_boxes.swap_remove(position);
  env.open_callback_scopes -= 1;
  // SAFETY: the address came from this environment's tracked allocation.
  let cb_scope = unsafe { Box::from_raw(scope as *mut NapiCallbackScope) };
  let async_id = cb_scope.async_id;
  drop(cb_scope);

  // Emit after hook
  if async_id > 0 {
    v8::callback_scope!(unsafe scope, env.context());
    let after_fn = v8::Local::new(scope, &env.async_hooks_after);
    let undef = v8::undefined(scope).into();
    let id_val = v8::Number::new(scope, async_id as f64).into();
    let _ = after_fn.call(scope, undef, &[id_val]);
  }

  napi_clear_last_error(env)
}
}

/// Opaque async context that mirrors Node.js async_hooks semantics.
/// Stores an async_id and the resource object. The async_id is used
/// to emit async_hooks init/before/after/destroy events into the JS
/// dispatcher supplied at `dlopen` time (see `nativeDlopen` in the
/// node-compat factory), which records the ALS context snapshot for
/// the id and restores it around `napi_make_callback` executions.
pub(super) struct NapiAsyncContext {
    #[allow(dead_code, reason = "prevents GC of the resource object")]
    resource: v8::Global<v8::Object>,
    async_id: i64,
}

napi_wrap! {
fn napi_async_init(
  env: *mut Env,
  async_resource: napi_value,
  async_resource_name: napi_value,
  result: *mut napi_async_context,
) -> napi_status {
  let env = check_env!(env);
  check_arg!(env, result);
  // Node.js requires async_resource_name to be provided.
  check_arg!(env, async_resource_name);

  let async_id = env
    .next_async_id
    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

  let resource = {
    v8::callback_scope!(unsafe scope, env.context());

    let obj = if async_resource.is_none() {
      // If no resource provided, create a new empty object (matching Node.js)
      v8::Object::new(scope)
    } else {
      // Node.js applies ToObject() coercion. If it fails (e.g. null/undefined),
      // propagate the error rather than silently substituting {}.
      let resource_local = async_resource.unwrap();
      match resource_local.to_object(scope) {
        Some(obj) => obj,
        None => {
          return napi_set_last_error(env, napi_object_expected);
        }
      }
    };

    // Node.js coerces async_resource_name to a string via ToString().
    let name_local: v8::Local<v8::Value> = (*async_resource_name).unwrap();
    let type_name: v8::Local<v8::Value> = match name_local.to_string(scope) {
      Some(s) => s.into(),
      None => {
        return napi_set_last_error(env, napi_string_expected);
      }
    };

    // Emit async_hooks init event
    let init_fn = v8::Local::new(scope, &env.async_hooks_init);
    let recv = v8::undefined(scope).into();
    let id = v8::Number::new(scope, async_id as f64).into();
    // triggerAsyncId = 0 means use the current execution async ID
    let trigger = v8::Number::new(scope, 0.0).into();
    let resource_val: v8::Local<v8::Value> = obj.into();
    let _ = init_fn.call(scope, recv, &[id, type_name, trigger, resource_val]);

    v8::Global::new(scope, obj)
  };

  let ctx = Box::into_raw(Box::new(NapiAsyncContext { resource, async_id }));
  env.async_contexts.push(ctx as usize);
  unsafe { *result = ctx as napi_async_context }
  napi_clear_last_error(env)
}
}

napi_wrap! {
fn napi_async_destroy(
  env: *mut Env,
  async_context: napi_async_context,
) -> napi_status {
  let env = check_env!(env);
  check_arg!(env, async_context);

  let address = async_context as usize;
  let Some(position) = env
    .async_contexts
    .iter()
    .rposition(|tracked| *tracked == address)
  else {
    return napi_set_last_error(env, napi_invalid_arg);
  };
  env.async_contexts.swap_remove(position);
  // SAFETY: the address came from this environment's tracked allocation.
  let ctx = unsafe { Box::from_raw(async_context as *mut NapiAsyncContext) };

  // Emit async_hooks destroy event
  {
    v8::callback_scope!(unsafe scope, env.context());
    let destroy_fn = v8::Local::new(scope, &env.async_hooks_destroy);
    let recv = v8::undefined(scope).into();
    let id = v8::Number::new(scope, ctx.async_id as f64).into();
    let _ = destroy_fn.call(scope, recv, &[id]);
  }

  drop(ctx);
  napi_clear_last_error(env)
}
}

napi_wrap! {
fn napi_make_callback<'s>(
  env: &'s mut Env,
  async_context: napi_async_context,
  recv: napi_value,
  func: napi_value,
  argc: usize,
  argv: *const napi_value<'s>,
  result: *mut napi_value<'s>,
) -> napi_status {
  check_arg!(env, recv);
  let args = match unsafe { crate::util::argv_values(argv, argc) } {
    Ok(values) => values,
    Err(status) => return status,
  };

  v8::callback_scope!(unsafe scope, env.context());

  // Get async_id from context if provided
  let async_id = if !async_context.is_null() {
    let ctx = unsafe { &*(async_context as *const NapiAsyncContext) };
    Some(ctx.async_id)
  } else {
    None
  };

  // Emit before hook
  if let Some(id) = async_id {
    let before_fn = v8::Local::new(scope, &env.async_hooks_before);
    let undef = v8::undefined(scope).into();
    let id_val = v8::Number::new(scope, id as f64).into();
    let _ = before_fn.call(scope, undef, &[id_val]);
  }

  let Some(recv) = recv.and_then(|v| v.to_object(scope)) else {
    // Emit after hook even on error
    if let Some(id) = async_id {
      let after_fn = v8::Local::new(scope, &env.async_hooks_after);
      let undef = v8::undefined(scope).into();
      let id_val = v8::Number::new(scope, id as f64).into();
      let _ = after_fn.call(scope, undef, &[id_val]);
    }
    return napi_object_expected;
  };

  let Some(func) =
    func.and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
  else {
    if let Some(id) = async_id {
      let after_fn = v8::Local::new(scope, &env.async_hooks_after);
      let undef = v8::undefined(scope).into();
      let id_val = v8::Number::new(scope, id as f64).into();
      let _ = after_fn.call(scope, undef, &[id_val]);
    }
    return napi_function_expected;
  };

  let call_result = func.call(scope, recv.into(), &args);

  // Emit after hook
  if let Some(id) = async_id {
    let after_fn = v8::Local::new(scope, &env.async_hooks_after);
    let undef = v8::undefined(scope).into();
    let id_val = v8::Number::new(scope, id as f64).into();
    let _ = after_fn.call(scope, undef, &[id_val]);
  }

  let Some(v) = call_result else {
    return napi_generic_failure;
  };

  // Node-API allows callers to pass `result = NULL` to discard the value.
  if !result.is_null() {
    unsafe {
      *result = v.into();
    }
  }

  napi_ok
}
}

napi_wrap! {
fn napi_create_buffer<'s>(
  env: &'s mut Env,
  length: usize,
  data: *mut *mut c_void,
  result: *mut napi_value<'s>,
) -> napi_status {
  check_arg!(env, result);

  v8::callback_scope!(unsafe scope, env.context());

  let ab = v8::ArrayBuffer::new(scope, length);

  let create_buffer = v8::Local::new(scope, &env.create_buffer);
  let recv = v8::null(scope).into();
  let Some(buffer) = create_buffer.call(scope, recv, &[ab.into()]) else {
    return napi_generic_failure;
  };

  if !data.is_null() {
    unsafe {
      *data = get_array_buffer_ptr(ab);
    }
  }

  unsafe {
    *result = buffer.into();
  }

  napi_ok
}
}

napi_wrap! {
fn napi_create_external_buffer<'s>(
  env: &'s mut Env,
  length: usize,
  data: *mut c_void,
  finalize_cb: Option<napi_finalize>,
  finalize_hint: *mut c_void,
  result: *mut napi_value<'s>,
) -> napi_status {
  check_arg!(env, result);

  let store = make_external_backing_store(
    env,
    data,
    length,
    finalize_cb,
    finalize_hint,
  );

  v8::callback_scope!(unsafe scope, env.context());
  let ab = v8::ArrayBuffer::with_backing_store(scope, &store.make_shared());

  let create_buffer = v8::Local::new(scope, &env.create_buffer);
  let recv = v8::null(scope).into();
  let Some(buffer) = create_buffer.call(scope, recv, &[ab.into()]) else {
    return napi_generic_failure;
  };

  unsafe {
    *result = buffer.into();
  }

  napi_ok
}
}

napi_wrap! {
fn napi_create_buffer_copy<'s>(
  env: &'s mut Env,
  length: usize,
  data: *mut c_void,
  result_data: *mut *mut c_void,
  result: *mut napi_value<'s>,
) -> napi_status {
  check_arg!(env, result);

  v8::callback_scope!(unsafe scope, env.context());

  let ab = v8::ArrayBuffer::new(scope, length);

  let create_buffer = v8::Local::new(scope, &env.create_buffer);
  let recv = v8::null(scope).into();
  let Some(buffer) = create_buffer.call(scope, recv, &[ab.into()]) else {
    return napi_generic_failure;
  };

  let ptr = get_array_buffer_ptr(ab);
  if length > 0 {
    check_arg!(env, data);
    // A zero-length copy must not reach `ptr::copy`: its pointers must be
    // non-null even when the count is zero. V8 returns a null pointer for an
    // empty backing store, so the copy is guarded by `length > 0`.
    check_arg!(env, ptr);
    // SAFETY: `data` holds `length` readable bytes and `ptr` is the start of a
    // freshly allocated buffer of at least `length` bytes. Both are non-null.
    unsafe {
      std::ptr::copy(data, ptr, length);
    }
  }

  if !result_data.is_null() {
    unsafe {
      *result_data = ptr;
    }
  }

  unsafe {
    *result = buffer.into();
  }

  napi_ok
}
}

napi_wrap! {
fn napi_is_buffer(
  env: &mut Env,
  value: napi_value,
  result: *mut bool,
) -> napi_status {
  check_arg!(env, value);
  check_arg!(env, result);

  v8::callback_scope!(unsafe scope, env.context());
  let Some(is_buffer) = &env.is_buffer else { return napi_generic_failure };
  let is_buffer = v8::Local::new(scope, is_buffer);
  let recv = v8::undefined(scope).into();
  let Some(value) = is_buffer.call(scope, recv, &[value.unwrap()]) else {
    return napi_generic_failure;
  };
  unsafe {
    *result = value.is_true();
  }

  napi_ok
}
}

napi_wrap! {
fn napi_get_buffer_info(
  env: *mut Env,
  value: napi_value,
  data: *mut *mut c_void,
  length: *mut usize,
) -> napi_status {
  let env = check_env!(env);
  check_arg!(env, value);

  // NB: Any TypedArray instance seems to be accepted by this function
  // in Node.js.
  let Some(ta) =
    value.and_then(|v| v8::Local::<v8::TypedArray>::try_from(v).ok())
  else {
    return napi_set_last_error(env, napi_invalid_arg);
  };

  if !data.is_null() {
    unsafe {
      *data = ta.data();
    }
  }

  if !length.is_null() {
    unsafe {
      *length = ta.byte_length();
    }
  }

  napi_clear_last_error(env)
}
}

napi_wrap! {
fn napi_get_node_version(
  env: *mut Env,
  result: *mut *const napi_node_version,
) -> napi_status {
  let env = check_env!(env);
  check_arg!(env, result);

  // Keep aligned with process.versions.node in vaeljs-core.
  const NODE_VERSION: napi_node_version = napi_node_version {
    major: 22,
    minor: 0,
    patch: 0,
    release: c"VaelJS".as_ptr(),
  };

  unsafe {
    *result = &NODE_VERSION as *const napi_node_version;
  }

  napi_clear_last_error(env)
}
}
