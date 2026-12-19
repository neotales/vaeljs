//! QuickJS host functions for the `node:ffi` facade.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rquickjs::function::Args;
use rquickjs::{
    Array, ArrayBuffer, Coerced, Ctx, FromJs, Function, IntoJs, Object, Persistent, Result,
    TypedArray, Value, qjs,
};
use vaeljs_ffi::{
    FfiArg, FfiError, FfiRuntime, FfiSignature, FfiType, FfiValue, MAX_TRANSFER_BYTES,
};

use crate::node_compat::throw_with_code;
use crate::reactor::{HostReactor, OpId};

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    reactor: &Rc<RefCell<HostReactor>>,
    runtime: &Rc<FfiRuntime>,
) -> Result<()> {
    let runtime = Rc::clone(runtime);
    let refs: Rc<RefCell<HashMap<u64, OpId>>> = Rc::new(RefCell::new(HashMap::new()));
    // Parsed-signature cache shared by call/register (NFFI-11).
    let signatures: Rc<RefCell<HashMap<String, Rc<FfiSignature>>>> =
        Rc::new(RefCell::new(HashMap::new()));

    host.set(
        "ffiSuffix",
        Function::new(ctx.clone(), || std::env::consts::DLL_EXTENSION.to_owned())?,
    )?;
    host.set("ffiCharSigned", !vaeljs_ffi::types::CHAR_UNSIGNED)?;

    let access_runtime = Rc::clone(&runtime);
    host.set(
        "ffiCheckAccess",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> Result<()> {
            access_runtime
                .check_access()
                .map_err(|error| throw_ffi(&ctx, error))
        })?,
    )?;

    let open_runtime = Rc::clone(&runtime);
    host.set(
        "ffiOpen",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, path: Value<'js>| -> Result<Value<'js>> {
                let path = if path.is_null() || path.is_undefined() {
                    None
                } else if path.is_string() {
                    Some(path.get::<String>()?)
                } else {
                    return Err(throw_with_code(
                        &ctx,
                        Some("TypeError"),
                        Some("ERR_INVALID_ARG_TYPE"),
                        "Library path must be a string or null",
                    ));
                };
                let handle = open_runtime
                    .open(path.as_deref())
                    .map_err(|error| throw_ffi(&ctx, error))?;
                bigint_from_u64(&ctx, handle)
            },
        )?,
    )?;

    let close_runtime = Rc::clone(&runtime);
    let close_refs = Rc::clone(&refs);
    let close_reactor = Rc::clone(reactor);
    host.set(
        "ffiClose",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, handle: Value<'js>| -> Result<()> {
                let handle = value_to_u64(&ctx, &handle, "handle")?;
                let removed = close_runtime
                    .close(handle)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                for pointer in removed {
                    if let Some(op_id) = close_refs.borrow_mut().remove(&pointer) {
                        close_reactor.borrow_mut().cancel_op(op_id);
                    }
                }
                Ok(())
            },
        )?,
    )?;

    let symbol_runtime = Rc::clone(&runtime);
    host.set(
        "ffiSymbol",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, handle: Value<'js>, name: Value<'js>| -> Result<Value<'js>> {
                let handle = value_to_u64(&ctx, &handle, "handle")?;
                if !name.is_string() {
                    return Err(throw_with_code(
                        &ctx,
                        Some("TypeError"),
                        Some("ERR_INVALID_ARG_TYPE"),
                        "Symbol name must be a string",
                    ));
                }
                let name = name.get::<String>()?;
                let pointer = symbol_runtime
                    .symbol(handle, &name)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                bigint_from_u64(&ctx, pointer)
            },
        )?,
    )?;

    let call_runtime = Rc::clone(&runtime);
    let call_signatures = Rc::clone(&signatures);
    host.set(
        "ffiCall",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  target: Value<'js>,
                  argument_types: Array<'js>,
                  return_type: String,
                  arguments: Array<'js>|
                  -> Result<Value<'js>> {
                let target = value_to_u64(&ctx, &target, "target")?;
                let mut names = Vec::with_capacity(argument_types.len());
                for index in 0..argument_types.len() {
                    names.push(argument_types.get::<String>(index)?);
                }
                let signature = cached_signature(&call_signatures, &names, &return_type)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                if arguments.len() != signature.arguments.len() {
                    return Err(throw_with_code(
                        &ctx,
                        Some("TypeError"),
                        Some("ERR_INVALID_ARG_VALUE"),
                        &format!(
                            "Invalid argument count: expected {}, got {}",
                            signature.arguments.len(),
                            arguments.len()
                        ),
                    ));
                }
                let mut values = Vec::with_capacity(signature.arguments.len());
                for (index, ty) in signature.arguments.iter().copied().enumerate() {
                    let value = arguments.get::<Value<'js>>(index)?;
                    values.push(convert_argument(&ctx, ty, value, index)?);
                }
                let returned = call_runtime
                    .call(&signature, target, &values)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                ffi_value_to_js(&ctx, signature.return_type, returned)
            },
        )?,
    )?;

    let read_runtime = Rc::clone(&runtime);
    host.set(
        "ffiRead",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  pointer: Value<'js>,
                  offset: f64,
                  ty: String|
                  -> Result<Value<'js>> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                let offset = checked_u64(&ctx, offset, "offset")?;
                let ty = FfiType::from_name(&ty).map_err(|error| throw_ffi(&ctx, error))?;
                let value = read_runtime
                    .read_scalar(pointer, offset, ty)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                ffi_value_to_js(&ctx, ty, value)
            },
        )?,
    )?;

    let write_runtime = Rc::clone(&runtime);
    host.set(
        "ffiWrite",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  pointer: Value<'js>,
                  offset: f64,
                  ty: String,
                  value: Value<'js>|
                  -> Result<()> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                let offset = checked_u64(&ctx, offset, "offset")?;
                let ty = FfiType::from_name(&ty).map_err(|error| throw_ffi(&ctx, error))?;
                let value = convert_write_value(&ctx, ty, value)?;
                write_runtime
                    .write_scalar(pointer, offset, ty, value)
                    .map_err(|error| throw_ffi(&ctx, error))
            },
        )?,
    )?;

    let export_runtime = Rc::clone(&runtime);
    host.set(
        "ffiExportBytes",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  pointer: Value<'js>,
                  len: f64,
                  bytes: TypedArray<'js, u8>|
                  -> Result<()> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                let len = checked_usize(&ctx, len, "len")?;
                export_runtime
                    .check_access()
                    .map_err(|error| throw_ffi(&ctx, error))?;
                // `as_raw` reports the engine's internal byte length (never a
                // mutable JS `length` property) and returns `None` for an
                // empty or detached backing store, where the pointer is null.
                let Some(raw) = bytes.as_raw() else {
                    return Ok(());
                };
                let actual = raw.len();
                if actual == 0 {
                    // Empty exports are a no-op even with a null destination.
                    return Ok(());
                }
                if actual > len {
                    return Err(throw_ffi(
                        &ctx,
                        FfiError::OutOfRange(format!(
                            "The value of \"len\" is out of range. It must be >= {actual}. Received {len}"
                        )),
                    ));
                }
                // SAFETY: the typed array owns a live backing store for this call.
                let bytes = unsafe { raw.as_ref() };
                export_runtime
                    .export_bytes(pointer, bytes)
                    .map_err(|error| throw_ffi(&ctx, error))
            },
        )?,
    )?;

    let string_runtime = Rc::clone(&runtime);
    host.set(
        "ffiToString",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, pointer: Value<'js>, max_len: f64| -> Result<Value<'js>> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                let max_len = checked_usize(&ctx, max_len, "maxLen")?;
                match string_runtime
                    .to_string(pointer, max_len)
                    .map_err(|error| throw_ffi(&ctx, error))?
                {
                    Some(value) => Ok(value.into_js(&ctx)?),
                    None => Ok(Value::new_null(ctx.clone())),
                }
            },
        )?,
    )?;

    let array_buffer_runtime = Rc::clone(&runtime);
    host.set(
        "ffiToArrayBuffer",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  pointer: Value<'js>,
                  length: f64,
                  copy: bool|
                  -> Result<ArrayBuffer<'js>> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                let length = checked_usize(&ctx, length, "length")?;
                if length == 0 {
                    // Match Node v26: an empty transfer is a valid empty
                    // ArrayBuffer even when the pointer is null.
                    return ArrayBuffer::new(ctx, Vec::<u8>::new());
                }
                if copy {
                    let bytes = array_buffer_runtime
                        .read_bytes(pointer, length)
                        .map_err(|error| throw_ffi(&ctx, error))?;
                    return ArrayBuffer::new(ctx, bytes);
                }
                if pointer == 0 {
                    return Err(throw_ffi(&ctx, FfiError::InvalidPointer));
                }
                if length > MAX_TRANSFER_BYTES {
                    return Err(throw_ffi(
                        &ctx,
                        FfiError::OutOfRange(format!(
                            "The requested length exceeds the {MAX_TRANSFER_BYTES} byte FFI transfer limit"
                        )),
                    ));
                }
                let raw = unsafe {
                    qjs::JS_NewArrayBuffer(
                        ctx.as_raw().as_ptr(),
                        pointer as usize as *mut u8,
                        length as u64,
                        0,
                        Some(ffi_array_buffer_noop),
                        std::ptr::null_mut(),
                        false,
                    )
                };
                if unsafe { qjs::JS_IsException(raw) } {
                    let exception = ctx.catch();
                    return Err(ctx.throw(exception));
                }
                // SAFETY: the value is newly created and owned by this context.
                let value = unsafe { Value::from_raw(ctx.clone(), raw) };
                let object = value.as_object().ok_or_else(|| {
                    throw_with_code(
                        &ctx,
                        Some("Error"),
                        Some("ERR_FFI_CALL_FAILED"),
                        "QuickJS did not return an ArrayBuffer object",
                    )
                })?;
                ArrayBuffer::from_object(object.clone()).ok_or_else(|| {
                    throw_with_code(
                        &ctx,
                        Some("Error"),
                        Some("ERR_FFI_CALL_FAILED"),
                        "QuickJS did not return an ArrayBuffer object",
                    )
                })
            },
        )?,
    )?;

    let raw_pointer_runtime = Rc::clone(&runtime);
    host.set(
        "ffiGetRawPointer",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, source: Value<'js>| -> Result<Value<'js>> {
                raw_pointer_runtime
                    .check_access()
                    .map_err(|error| throw_ffi(&ctx, error))?;
                // `Object::is_array_buffer` uses `JS_GetArrayBuffer` and leaves a
                // pending QuickJS exception for non-ArrayBuffer objects, so check
                // typed arrays first and clear the probe exception on failure.
                if let Some(object) = source.as_object()
                    && let Some(view) = object.as_typed_array::<u8>()
                {
                    // QuickJS allocates one byte for a zero-length buffer, so
                    // report `0n` for empty views like V8 does instead of
                    // leaking that placeholder address.
                    let pointer = match view.as_raw() {
                        Some(raw) => match raw.len() {
                            0 => 0,
                            _ => raw.as_ptr() as *mut u8 as usize as u64,
                        },
                        None => 0,
                    };
                    return bigint_from_u64(&ctx, pointer);
                }
                let mut length = 0u64;
                let pointer = unsafe {
                    qjs::JS_GetArrayBuffer(ctx.as_raw().as_ptr(), &mut length, source.as_raw())
                };
                if !pointer.is_null() {
                    if length == 0 {
                        return bigint_from_u64(&ctx, 0);
                    }
                    return bigint_from_u64(&ctx, pointer as usize as u64);
                }
                // A valid zero-length ArrayBuffer has a null data pointer but
                // raises no exception; report `0n` like V8 does.
                if !ctx.has_exception() {
                    return bigint_from_u64(&ctx, 0);
                }
                let _ = ctx.catch();
                Err(throw_with_code(
                    &ctx,
                    Some("TypeError"),
                    Some("ERR_INVALID_ARG_TYPE"),
                    "The first argument must be a Buffer, ArrayBuffer, SharedArrayBuffer, or ArrayBufferView",
                ))
            },
        )?,
    )?;

    let register_runtime = Rc::clone(&runtime);
    let register_signatures = Rc::clone(&signatures);
    host.set(
        "ffiRegisterCallback",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  owner: Value<'js>,
                  argument_types: Array<'js>,
                  return_type: String,
                  function: Function<'js>|
                  -> Result<Value<'js>> {
                let owner = value_to_u64(&ctx, &owner, "owner")?;
                let mut names = Vec::with_capacity(argument_types.len());
                for index in 0..argument_types.len() {
                    names.push(argument_types.get::<String>(index)?);
                }
                let signature = cached_signature(&register_signatures, &names, &return_type)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                let raw_ctx = ctx.as_raw();
                let persistent = Persistent::save(&ctx, function);
                let callback_signature = (*signature).clone();
                let handler = Box::new(move |args: &[FfiValue]| {
                    invoke_lite_callback(raw_ctx, &persistent, &callback_signature, args)
                });
                let pointer = register_runtime
                    .register_callback(Some(owner), (*signature).clone(), handler)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                bigint_from_u64(&ctx, pointer)
            },
        )?,
    )?;

    let unregister_runtime = Rc::clone(&runtime);
    let unregister_refs = Rc::clone(&refs);
    let unregister_reactor = Rc::clone(reactor);
    host.set(
        "ffiUnregisterCallback",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, pointer: Value<'js>| -> Result<()> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                unregister_runtime
                    .unregister_callback(pointer)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                if let Some(op_id) = unregister_refs.borrow_mut().remove(&pointer) {
                    unregister_reactor.borrow_mut().cancel_op(op_id);
                }
                Ok(())
            },
        )?,
    )?;

    let check_runtime = Rc::clone(&runtime);
    host.set(
        "ffiRefCallbackCheck",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, pointer: Value<'js>| -> Result<()> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                if check_runtime.callback_ref_count(pointer).is_none() {
                    return Err(throw_with_code(
                        &ctx,
                        Some("TypeError"),
                        Some("ERR_INVALID_ARG_VALUE"),
                        "Callback not found",
                    ));
                }
                Ok(())
            },
        )?,
    )?;

    let ref_runtime = Rc::clone(&runtime);
    let ref_refs = Rc::clone(&refs);
    let ref_reactor = Rc::clone(reactor);
    host.set(
        "ffiRefCallback",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, pointer: Value<'js>| -> Result<()> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                let mut refs = ref_refs.borrow_mut();
                if refs.contains_key(&pointer) {
                    // refCallback is idempotent: a second call must not bump
                    // the native refcount (Node v26 behaviour).
                    return Ok(());
                }
                ref_runtime
                    .set_callback_ref(pointer, true)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                let (op_id, _promise) =
                    ref_reactor.borrow_mut().create_promise(&ctx, false, None)?;
                refs.insert(pointer, op_id);
                Ok(())
            },
        )?,
    )?;

    let unref_runtime = Rc::clone(&runtime);
    let unref_refs = Rc::clone(&refs);
    let unref_reactor = Rc::clone(reactor);
    host.set(
        "ffiUnrefCallback",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, pointer: Value<'js>| -> Result<()> {
                let pointer = value_to_u64(&ctx, &pointer, "pointer")?;
                unref_runtime
                    .set_callback_ref(pointer, false)
                    .map_err(|error| throw_ffi(&ctx, error))?;
                if let Some(op_id) = unref_refs.borrow_mut().remove(&pointer) {
                    unref_reactor.borrow_mut().cancel_op(op_id);
                }
                Ok(())
            },
        )?,
    )?;

    Ok(())
}

fn invoke_lite_callback(
    raw_ctx: std::ptr::NonNull<qjs::JSContext>,
    function: &Persistent<Function<'static>>,
    signature: &FfiSignature,
    arguments: &[FfiValue],
) -> std::result::Result<FfiValue, FfiError> {
    // SAFETY: the libffi trampoline checks that this is the owner thread before
    // calling the handler. `Ctx::from_raw` duplicates the context reference.
    let ctx = unsafe { Ctx::from_raw(raw_ctx) };
    let function = function
        .clone()
        .restore(&ctx)
        .map_err(|error| FfiError::CallFailed(format!("QuickJS callback: {error}")))?;
    let mut args = Args::new(ctx.clone(), signature.arguments.len());
    for (ty, value) in signature.arguments.iter().copied().zip(arguments) {
        let value = ffi_value_to_js(&ctx, ty, *value)
            .map_err(|error| FfiError::CallFailed(format!("QuickJS callback: {error}")))?;
        args.push_arg(value)
            .map_err(|error| FfiError::CallFailed(format!("QuickJS callback: {error}")))?;
    }
    let result: Value = function.call_arg(args).map_err(|error| {
        let _ = ctx.catch();
        FfiError::CallFailed(format!("JavaScript FFI callback threw: {error}"))
    })?;
    js_return_to_ffi(&ctx, signature.return_type, result)
}

/// Parsed-signature cache (NFFI-11): the JS facade already canonicalizes
/// type names, so the comma-joined key is unambiguous. Cleared wholesale
/// at the bound.
fn cached_signature(
    cache: &Rc<RefCell<HashMap<String, Rc<FfiSignature>>>>,
    names: &[String],
    return_type: &str,
) -> std::result::Result<Rc<FfiSignature>, FfiError> {
    let key = format!("{}->{}", names.join(","), return_type);
    if let Some(hit) = cache.borrow().get(&key) {
        return Ok(Rc::clone(hit));
    }
    let signature = Rc::new(FfiSignature::from_names(names, return_type)?);
    let mut cache = cache.borrow_mut();
    if cache.len() >= 512 {
        cache.clear();
    }
    cache.insert(key, Rc::clone(&signature));
    Ok(signature)
}

/// ECMAScript `ToBoolean` via QuickJS `JS_ToBool` (through
/// `Coerced<bool>`), matching the V8 backend's `boolean_value` for every
/// JS value kind — strings, bigints, objects (NFFI-08).
fn js_to_bool<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> bool {
    Coerced::<bool>::from_js(ctx, value.clone())
        .map(|coerced| coerced.0)
        .unwrap_or(false)
}

fn throw_ffi(ctx: &Ctx<'_>, error: FfiError) -> rquickjs::Error {
    throw_with_code(
        ctx,
        Some(error.class()),
        Some(error.code()),
        error.message(),
    )
}

fn bigint_from_u64<'js>(ctx: &Ctx<'js>, value: u64) -> Result<Value<'js>> {
    let raw = unsafe { qjs::JS_NewBigUint64(ctx.as_raw().as_ptr(), value) };
    if unsafe { qjs::JS_IsException(raw) } {
        let exception = ctx.catch();
        return Err(ctx.throw(exception));
    }
    // SAFETY: the value is newly created and owned by this context.
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

fn bigint_from_i64<'js>(ctx: &Ctx<'js>, value: i64) -> Result<Value<'js>> {
    let raw = unsafe { qjs::JS_NewBigInt64(ctx.as_raw().as_ptr(), value) };
    if unsafe { qjs::JS_IsException(raw) } {
        let exception = ctx.catch();
        return Err(ctx.throw(exception));
    }
    // SAFETY: see `bigint_from_u64`.
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

/// Converts a BigInt to its decimal text. QuickJS's `JS_ToBigUint64` /
/// `JS_ToBigInt64` silently wrap modulo 2^64, so the decimal form is parsed
/// with explicit range checks instead.
fn bigint_decimal<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Option<String> {
    Coerced::<String>::from_js(ctx, value.clone())
        .ok()
        .map(|text| text.0)
}

fn value_to_u64<'js>(ctx: &Ctx<'js>, value: &Value<'js>, name: &str) -> Result<u64> {
    if value.is_big_int() {
        let parsed = bigint_decimal(ctx, value)
            .and_then(|text| text.parse::<u128>().ok())
            .and_then(|number| u64::try_from(number).ok());
        if let Some(number) = parsed {
            return Ok(number);
        }
        return Err(throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            &format!("The {name} must be a non-negative uint64 bigint"),
        ));
    }
    if let Some(number) = value.as_number()
        && number.is_finite()
        && number >= 0.0
        && number.fract() == 0.0
        && number <= 9_007_199_254_740_991.0
    {
        return Ok(number as u64);
    }
    Err(throw_with_code(
        ctx,
        Some("TypeError"),
        Some("ERR_INVALID_ARG_VALUE"),
        &format!("The {name} must be a non-negative bigint"),
    ))
}

fn value_to_i64<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<i64> {
    if value.is_big_int() {
        let parsed = bigint_decimal(ctx, value)
            .and_then(|text| text.parse::<i128>().ok())
            .and_then(|number| i64::try_from(number).ok());
        if let Some(number) = parsed {
            return Ok(number);
        }
        return Err(throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "Value must be an int64",
        ));
    }
    if let Some(number) = value.as_number()
        && number.is_finite()
        && number.fract() == 0.0
        && number.abs() <= 9_007_199_254_740_991.0
    {
        return Ok(number as i64);
    }
    Err(throw_with_code(
        ctx,
        Some("TypeError"),
        Some("ERR_INVALID_ARG_VALUE"),
        "Value must be an int64",
    ))
}

fn convert_argument<'js>(
    ctx: &Ctx<'js>,
    ty: FfiType,
    value: Value<'js>,
    index: usize,
) -> Result<FfiArg> {
    match ty {
        FfiType::Void => Err(throw_with_code(
            ctx,
            Some("TypeError"),
            Some("ERR_INVALID_ARG_VALUE"),
            "A function argument must not be 'void'",
        )),
        FfiType::Pointer | FfiType::Buffer | FfiType::ArrayBuffer | FfiType::Function => {
            if value.is_null() || value.is_undefined() {
                Ok(FfiArg::Pointer(0))
            } else if value.is_big_int() {
                Ok(FfiArg::Pointer(value_to_u64(ctx, &value, "argument")?))
            } else if value.is_string() {
                Ok(FfiArg::String(value.get::<String>()?))
            } else {
                Err(argument_error(
                    ctx,
                    index,
                    "must be a buffer, an ArrayBuffer, or a bigint",
                ))
            }
        }
        FfiType::String => {
            if !value.is_string() {
                return Err(argument_error(ctx, index, "must be a string"));
            }
            Ok(FfiArg::String(value.get::<String>()?))
        }
        FfiType::Bool => Ok(FfiArg::Bool(js_to_bool(ctx, &value))),
        FfiType::Char | FfiType::Int8 | FfiType::Int16 | FfiType::Int32 | FfiType::Int64 => {
            Ok(FfiArg::I64(value_to_i64(ctx, &value)?))
        }
        FfiType::Uint8 | FfiType::Uint16 | FfiType::Uint32 | FfiType::Uint64 => {
            Ok(FfiArg::U64(value_to_u64(ctx, &value, "argument")?))
        }
        FfiType::Float | FfiType::Float32 => value
            .as_number()
            .map(|value| FfiArg::F32(value as f32))
            .ok_or_else(|| argument_error(ctx, index, "must be a number")),
        FfiType::Double | FfiType::Float64 => value
            .as_number()
            .map(FfiArg::F64)
            .ok_or_else(|| argument_error(ctx, index, "must be a number")),
    }
}

fn argument_error(ctx: &Ctx<'_>, index: usize, message: &str) -> rquickjs::Error {
    throw_with_code(
        ctx,
        Some("TypeError"),
        Some("ERR_INVALID_ARG_VALUE"),
        &format!("Argument {index} {message}"),
    )
}

fn convert_write_value<'js>(ctx: &Ctx<'js>, ty: FfiType, value: Value<'js>) -> Result<FfiValue> {
    match ty {
        FfiType::Void => Err(throw_with_code(
            ctx,
            Some("TypeError"),
            Some("ERR_INVALID_ARG_VALUE"),
            "Value must not be 'void'",
        )),
        FfiType::Pointer
        | FfiType::Buffer
        | FfiType::ArrayBuffer
        | FfiType::Function
        | FfiType::String => {
            if value.is_null() || value.is_undefined() {
                Ok(FfiValue::Pointer(0))
            } else if value.is_big_int() {
                Ok(FfiValue::Pointer(value_to_u64(ctx, &value, "value")?))
            } else {
                Err(argument_error(
                    ctx,
                    0,
                    "must be a buffer, an ArrayBuffer, or a bigint",
                ))
            }
        }
        FfiType::Bool => Ok(FfiValue::Bool(js_to_bool(ctx, &value))),
        FfiType::Char | FfiType::Int8 | FfiType::Int16 | FfiType::Int32 | FfiType::Int64 => {
            Ok(FfiValue::I64(value_to_i64(ctx, &value)?))
        }
        FfiType::Uint8 | FfiType::Uint16 | FfiType::Uint32 | FfiType::Uint64 => {
            Ok(FfiValue::U64(value_to_u64(ctx, &value, "value")?))
        }
        FfiType::Float | FfiType::Float32 | FfiType::Double | FfiType::Float64 => value
            .as_number()
            .map(FfiValue::F64)
            .ok_or_else(|| argument_error(ctx, 0, "must be a number")),
    }
}

fn ffi_value_to_js<'js>(ctx: &Ctx<'js>, ty: FfiType, value: FfiValue) -> Result<Value<'js>> {
    match (ty, value) {
        (FfiType::Void, _) => Ok(Value::new_undefined(ctx.clone())),
        (FfiType::Int64, FfiValue::I64(value)) => bigint_from_i64(ctx, value),
        (FfiType::Uint64, FfiValue::U64(value)) => bigint_from_u64(ctx, value),
        (_, FfiValue::Pointer(value)) => bigint_from_u64(ctx, value),
        (_, FfiValue::I64(value)) => Ok(value.into_js(ctx)?),
        (_, FfiValue::U64(value)) => Ok(value.into_js(ctx)?),
        (_, FfiValue::F64(value)) => Ok(value.into_js(ctx)?),
        (_, FfiValue::Bool(value)) => Ok(u8::from(value).into_js(ctx)?),
        (_, FfiValue::Void) => Ok(Value::new_undefined(ctx.clone())),
    }
}

fn js_return_to_ffi<'js>(
    ctx: &Ctx<'js>,
    ty: FfiType,
    value: Value<'js>,
) -> std::result::Result<FfiValue, FfiError> {
    let invalid = || {
        FfiError::CallFailed(format!(
            "JavaScript FFI callback returned a value that is not a {}",
            ty.as_str()
        ))
    };
    match ty {
        FfiType::Void => Ok(FfiValue::Void),
        FfiType::Pointer
        | FfiType::Buffer
        | FfiType::ArrayBuffer
        | FfiType::Function
        | FfiType::String => {
            if value.is_null() || value.is_undefined() {
                Ok(FfiValue::Pointer(0))
            } else {
                value_to_u64(ctx, &value, "pointer")
                    .map(FfiValue::Pointer)
                    .map_err(|_| invalid())
            }
        }
        FfiType::Bool => Ok(FfiValue::Bool(js_to_bool(ctx, &value))),
        FfiType::Char | FfiType::Int8 | FfiType::Int16 | FfiType::Int32 | FfiType::Int64 => {
            value_to_i64(ctx, &value)
                .map(FfiValue::I64)
                .map_err(|_| invalid())
        }
        FfiType::Uint8 | FfiType::Uint16 | FfiType::Uint32 | FfiType::Uint64 => {
            value_to_u64(ctx, &value, "value")
                .map(FfiValue::U64)
                .map_err(|_| invalid())
        }
        FfiType::Float | FfiType::Float32 | FfiType::Double | FfiType::Float64 => {
            value.as_number().map(FfiValue::F64).ok_or_else(invalid)
        }
    }
}

unsafe extern "C" fn ffi_array_buffer_noop(
    _runtime: *mut qjs::JSRuntime,
    _opaque: *mut std::ffi::c_void,
    _pointer: *mut std::ffi::c_void,
    _size: qjs::size_t,
) -> *mut std::ffi::c_void {
    std::ptr::null_mut()
}

fn checked_u64(ctx: &Ctx<'_>, value: f64, name: &str) -> Result<u64> {
    if !value.is_finite() || value < 0.0 || value.fract() != 0.0 {
        return Err(throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            &format!("The {name} must be a non-negative integer"),
        ));
    }
    if value > 9_007_199_254_740_991.0 {
        return Err(throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            &format!("The {name} must be a safe integer"),
        ));
    }
    Ok(value as u64)
}

fn checked_usize(ctx: &Ctx<'_>, value: f64, name: &str) -> Result<usize> {
    let value = checked_u64(ctx, value, name)?;
    usize::try_from(value).map_err(|_| {
        throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            &format!("The {name} is too large"),
        )
    })
}
