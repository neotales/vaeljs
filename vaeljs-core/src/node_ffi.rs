//! V8 host ops for the `node:ffi` facade.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use deno_core::op2;
use deno_core::v8;
use deno_core::{JsRuntime, OpState};
use vaeljs_ffi::{FfiArg, FfiError, FfiRuntime, FfiSignature, FfiType, FfiValue};

use crate::node_compat::NodeOpError;

/// Per-isolate FFI state.
pub(crate) struct FfiState {
    pub(crate) runtime: Rc<FfiRuntime>,
    pub(crate) refs: Rc<RefCell<FfiRefTable>>,
    /// Parsed-signature cache shared by call/register so per-call type
    /// name deserialization + `FfiType::from_name` matching happens once
    /// per distinct signature (NFFI-11). Cleared wholesale at the bound.
    pub(crate) signatures: Rc<RefCell<HashMap<String, Rc<FfiSignature>>>>,
}

impl Drop for FfiState {
    fn drop(&mut self) {
        // Drop V8 `Global` roots while the isolate is still alive.
        self.runtime.shutdown();
    }
}

/// Event-loop keepalive entries for ref'd callbacks.
#[derive(Default)]
pub(crate) struct FfiRefTable {
    active: HashMap<u64, Arc<RefEntry>>,
}

struct RefEntry {
    notify: tokio::sync::Notify,
    cancelled: AtomicBool,
}

impl FfiRefTable {
    fn contains(&self, pointer: u64) -> bool {
        self.active.contains_key(&pointer)
    }

    fn retain(&mut self, pointer: u64) -> Arc<RefEntry> {
        Arc::clone(self.active.entry(pointer).or_insert_with(|| {
            Arc::new(RefEntry {
                notify: tokio::sync::Notify::new(),
                cancelled: AtomicBool::new(false),
            })
        }))
    }

    fn release(&mut self, pointer: u64) {
        if let Some(entry) = self.active.remove(&pointer) {
            entry.cancelled.store(true, Ordering::Release);
            entry.notify.notify_waiters();
        }
    }

    fn release_all(&mut self, pointers: &[u64]) {
        for pointer in pointers {
            self.release(*pointer);
        }
    }
}

/// Installs the per-isolate FFI state. Called after `node_compat::install`.
pub(crate) fn configure(js: &mut JsRuntime, allow: bool) {
    let state = FfiState {
        runtime: Rc::new(FfiRuntime::new(allow)),
        refs: Rc::new(RefCell::new(FfiRefTable::default())),
        signatures: Rc::new(RefCell::new(HashMap::new())),
    };
    js.op_state().borrow_mut().put(state);
}

fn cached_signature(
    cache_cell: &Rc<RefCell<HashMap<String, Rc<FfiSignature>>>>,
    argument_types: &[String],
    return_type: &str,
) -> Result<Rc<FfiSignature>, NodeOpError> {
    let key = format!("{}->{}", argument_types.join(","), return_type);
    if let Some(hit) = cache_cell.borrow().get(&key) {
        return Ok(Rc::clone(hit));
    }
    let signature =
        Rc::new(FfiSignature::from_names(argument_types, return_type).map_err(op_error)?);
    let mut cache = cache_cell.borrow_mut();
    if cache.len() >= 512 {
        cache.clear();
    }
    cache.insert(key, Rc::clone(&signature));
    Ok(signature)
}

fn runtime(state: &OpState) -> Result<Rc<FfiRuntime>, NodeOpError> {
    state
        .try_borrow::<FfiState>()
        .map(|state| Rc::clone(&state.runtime))
        .ok_or_else(|| NodeOpError::new("Error", None, "node:ffi is not initialized"))
}

fn op_error(error: FfiError) -> NodeOpError {
    NodeOpError::new(error.class(), Some(error.code()), error.message())
}

fn argument_type_error(index: usize, message: &str) -> NodeOpError {
    NodeOpError::new(
        "TypeError",
        Some("ERR_INVALID_ARG_VALUE"),
        format!("Argument {index} {message}"),
    )
}

#[op2]
#[string]
pub(crate) fn op_node_ffi_suffix() -> String {
    std::env::consts::DLL_EXTENSION.to_owned()
}

#[op2(fast)]
pub(crate) fn op_node_ffi_check_access(state: &OpState) -> Result<(), NodeOpError> {
    runtime(state)?.check_access().map_err(op_error)
}

#[op2]
pub(crate) fn op_node_ffi_open<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    path: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::BigInt>, NodeOpError> {
    let path = if path.is_null() || path.is_undefined() {
        None
    } else if path.is_string() {
        Some(path.to_rust_string_lossy(scope))
    } else {
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_TYPE"),
            "Library path must be a string or null",
        ));
    };
    let handle = runtime(state)?.open(path.as_deref()).map_err(op_error)?;
    Ok(v8::BigInt::new_from_u64(scope, handle))
}

#[op2(fast)]
pub(crate) fn op_node_ffi_close(state: &OpState, #[bigint] handle: u64) -> Result<(), NodeOpError> {
    // Clone the `Rc`s and release the `OpState` borrow before `close()` can
    // `dlclose` a library: destructors and `DT_FINI` code must not run while
    // the op-state borrow is live.
    let (runtime, refs) = {
        let state = state
            .try_borrow::<FfiState>()
            .ok_or_else(|| NodeOpError::new("Error", None, "node:ffi is not initialized"))?;
        (Rc::clone(&state.runtime), Rc::clone(&state.refs))
    };
    let removed = runtime.close(handle).map_err(op_error)?;
    refs.borrow_mut().release_all(&removed);
    Ok(())
}

#[op2]
pub(crate) fn op_node_ffi_symbol<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    #[bigint] handle: u64,
    name: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::BigInt>, NodeOpError> {
    if !name.is_string() {
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_TYPE"),
            "Symbol name must be a string",
        ));
    }
    let name = name.to_rust_string_lossy(scope);
    let pointer = runtime(state)?.symbol(handle, &name).map_err(op_error)?;
    Ok(v8::BigInt::new_from_u64(scope, pointer))
}

#[op2(reentrant)]
pub(crate) fn op_node_ffi_call<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    #[bigint] target: u64,
    #[serde] argument_types: Vec<String>,
    #[string] return_type: &str,
    arguments: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    // Clone the `Rc`s out and drop the OpState borrow before dispatch:
    // a native call may synchronously re-enter JS (callbacks) and FFI ops.
    let (runtime_rc, signatures_rc) = {
        let ffi_state = state
            .try_borrow::<FfiState>()
            .ok_or_else(|| NodeOpError::new("Error", None, "node:ffi is not initialized"))?;
        (
            Rc::clone(&ffi_state.runtime),
            Rc::clone(&ffi_state.signatures),
        )
    };
    let signature = cached_signature(&signatures_rc, &argument_types, return_type)?;
    let Some(arguments) = arguments
        .is_array()
        .then(|| arguments.cast::<v8::Array>())
        .filter(|array| array.length() as usize == signature.arguments.len())
    else {
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_VALUE"),
            format!(
                "Invalid argument count: expected {}",
                signature.arguments.len()
            ),
        ));
    };
    let runtime = runtime_rc;
    let mut values = Vec::with_capacity(signature.arguments.len());
    for (index, ty) in signature.arguments.iter().copied().enumerate() {
        let key = v8::Integer::new(scope, index as i32);
        let value = arguments
            .get(scope, key.into())
            .ok_or_else(|| argument_type_error(index, "is missing"))?;
        values.push(convert_argument(scope, ty, value, index)?);
    }
    let returned = runtime
        .call(&signature, target, &values)
        .map_err(op_error)?;
    Ok(ffi_value_to_v8(scope, signature.return_type, returned))
}

fn convert_argument<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    ty: FfiType,
    value: v8::Local<'s, v8::Value>,
    index: usize,
) -> Result<FfiArg, NodeOpError> {
    match ty {
        FfiType::Void => Err(argument_type_error(index, "must not be 'void'")),
        FfiType::Pointer | FfiType::Buffer | FfiType::ArrayBuffer | FfiType::Function => {
            if value.is_null() || value.is_undefined() {
                Ok(FfiArg::Pointer(0))
            } else if value.is_big_int() {
                let (pointer, lossless) = value
                    .to_big_int(scope)
                    .ok_or_else(|| argument_type_error(index, "must be a bigint pointer"))?
                    .u64_value();
                if !lossless {
                    return Err(argument_type_error(
                        index,
                        "must be a non-negative pointer bigint",
                    ));
                }
                Ok(FfiArg::Pointer(pointer))
            } else if value.is_string() {
                Ok(FfiArg::String(value.to_rust_string_lossy(scope)))
            } else {
                Err(argument_type_error(
                    index,
                    "must be a buffer, an ArrayBuffer, or a bigint",
                ))
            }
        }
        FfiType::String => {
            if !value.is_string() {
                return Err(argument_type_error(index, "must be a string"));
            }
            Ok(FfiArg::String(value.to_rust_string_lossy(scope)))
        }
        FfiType::Bool => {
            if value.is_boolean() {
                Ok(FfiArg::Bool(value.boolean_value(scope)))
            } else if let Some(number) = value.number_value(scope) {
                Ok(FfiArg::Bool(number != 0.0))
            } else if value.is_big_int() {
                Ok(FfiArg::Bool(
                    value
                        .to_big_int(scope)
                        .is_some_and(|value| value.u64_value().0 != 0),
                ))
            } else {
                Err(argument_type_error(index, "must be a bool"))
            }
        }
        FfiType::Char | FfiType::Int8 | FfiType::Int16 | FfiType::Int32 | FfiType::Int64 => {
            if value.is_big_int() {
                let (number, lossless) = value
                    .to_big_int(scope)
                    .ok_or_else(|| argument_type_error(index, "must be an integer"))?
                    .i64_value();
                if !lossless {
                    return Err(argument_type_error(index, "is outside the integer range"));
                }
                Ok(FfiArg::I64(number))
            } else if let Some(number) = value.integer_value(scope) {
                Ok(FfiArg::I64(number))
            } else {
                Err(argument_type_error(index, "must be an integer"))
            }
        }
        FfiType::Uint8 | FfiType::Uint16 | FfiType::Uint32 | FfiType::Uint64 => {
            if value.is_big_int() {
                let (number, lossless) = value
                    .to_big_int(scope)
                    .ok_or_else(|| argument_type_error(index, "must be an unsigned integer"))?
                    .u64_value();
                if !lossless {
                    return Err(argument_type_error(
                        index,
                        "is outside the unsigned integer range",
                    ));
                }
                Ok(FfiArg::U64(number))
            } else if let Some(number) = value.integer_value(scope) {
                u64::try_from(number).map(FfiArg::U64).map_err(|_| {
                    argument_type_error(index, "is outside the unsigned integer range")
                })
            } else {
                Err(argument_type_error(index, "must be an unsigned integer"))
            }
        }
        FfiType::Float | FfiType::Float32 => value
            .number_value(scope)
            .map(|value| FfiArg::F32(value as f32))
            .ok_or_else(|| argument_type_error(index, "must be a number")),
        FfiType::Double | FfiType::Float64 => value
            .number_value(scope)
            .map(FfiArg::F64)
            .ok_or_else(|| argument_type_error(index, "must be a number")),
    }
}

fn ffi_value_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    ty: FfiType,
    value: FfiValue,
) -> v8::Local<'s, v8::Value> {
    match (ty, value) {
        (FfiType::Void, _) => v8::undefined(scope).into(),
        (_, FfiValue::Pointer(value)) => v8::BigInt::new_from_u64(scope, value).into(),
        (FfiType::Int64, FfiValue::I64(value)) => v8::BigInt::new_from_i64(scope, value).into(),
        (FfiType::Uint64, FfiValue::U64(value)) => v8::BigInt::new_from_u64(scope, value).into(),
        (_, FfiValue::I64(value)) => v8::Number::new(scope, value as f64).into(),
        (_, FfiValue::U64(value)) => v8::Number::new(scope, value as f64).into(),
        (_, FfiValue::F64(value)) => v8::Number::new(scope, value).into(),
        (_, FfiValue::Bool(value)) => v8::Number::new(scope, f64::from(u8::from(value))).into(),
        (_, FfiValue::Void) => v8::undefined(scope).into(),
    }
}

#[op2]
pub(crate) fn op_node_ffi_read<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    #[bigint] pointer: u64,
    offset: f64,
    #[string] ty: &str,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let ty = FfiType::from_name(ty).map_err(op_error)?;
    let offset = checked_u64(offset, "offset")?;
    let value = runtime(state)?
        .read_scalar(pointer, offset, ty)
        .map_err(op_error)?;
    Ok(ffi_value_to_v8(scope, ty, value))
}

#[op2(fast)]
pub(crate) fn op_node_ffi_write<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    #[bigint] pointer: u64,
    offset: f64,
    #[string] ty: &str,
    value: v8::Local<'s, v8::Value>,
) -> Result<(), NodeOpError> {
    let ty = FfiType::from_name(ty).map_err(op_error)?;
    let offset = checked_u64(offset, "offset")?;
    let value = convert_write_value(scope, ty, value)?;
    runtime(state)?
        .write_scalar(pointer, offset, ty, value)
        .map_err(op_error)
}

fn convert_write_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    ty: FfiType,
    value: v8::Local<'s, v8::Value>,
) -> Result<FfiValue, NodeOpError> {
    match ty {
        FfiType::Void => Err(NodeOpError::new(
            "TypeError",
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
                let (pointer, lossless) = value
                    .to_big_int(scope)
                    .ok_or_else(|| argument_type_error(0, "must be a bigint pointer"))?
                    .u64_value();
                if !lossless {
                    return Err(argument_type_error(
                        0,
                        "must be a non-negative pointer bigint",
                    ));
                }
                Ok(FfiValue::Pointer(pointer))
            } else {
                Err(argument_type_error(
                    0,
                    "must be a buffer, an ArrayBuffer, or a bigint",
                ))
            }
        }
        FfiType::Bool => {
            if value.is_boolean() {
                Ok(FfiValue::Bool(value.boolean_value(scope)))
            } else if let Some(number) = value.number_value(scope) {
                Ok(FfiValue::Bool(number != 0.0))
            } else {
                Err(argument_type_error(0, "must be a bool"))
            }
        }
        FfiType::Char | FfiType::Int8 | FfiType::Int16 | FfiType::Int32 | FfiType::Int64 => {
            if value.is_big_int() {
                let (number, lossless) = value
                    .to_big_int(scope)
                    .ok_or_else(|| argument_type_error(0, "must be an integer"))?
                    .i64_value();
                if !lossless {
                    return Err(argument_type_error(0, "is outside the integer range"));
                }
                Ok(FfiValue::I64(number))
            } else {
                value
                    .integer_value(scope)
                    .map(FfiValue::I64)
                    .ok_or_else(|| argument_type_error(0, "must be an integer"))
            }
        }
        FfiType::Uint8 | FfiType::Uint16 | FfiType::Uint32 | FfiType::Uint64 => {
            if value.is_big_int() {
                let (number, lossless) = value
                    .to_big_int(scope)
                    .ok_or_else(|| argument_type_error(0, "must be an unsigned integer"))?
                    .u64_value();
                if !lossless {
                    return Err(argument_type_error(
                        0,
                        "is outside the unsigned integer range",
                    ));
                }
                Ok(FfiValue::U64(number))
            } else {
                value
                    .integer_value(scope)
                    .and_then(|number| u64::try_from(number).ok())
                    .map(FfiValue::U64)
                    .ok_or_else(|| argument_type_error(0, "must be an unsigned integer"))
            }
        }
        FfiType::Float | FfiType::Float32 => value
            .number_value(scope)
            .map(FfiValue::F64)
            .ok_or_else(|| argument_type_error(0, "must be a number")),
        FfiType::Double | FfiType::Float64 => value
            .number_value(scope)
            .map(FfiValue::F64)
            .ok_or_else(|| argument_type_error(0, "must be a number")),
    }
}

#[op2(fast)]
pub(crate) fn op_node_ffi_export_bytes(
    state: &OpState,
    #[bigint] pointer: u64,
    len: f64,
    bytes: v8::Local<'_, v8::Value>,
) -> Result<(), NodeOpError> {
    let len = checked_usize(len, "len")?;
    let runtime = runtime(state)?;
    runtime.check_access().map_err(op_error)?;
    if !bytes.is_array_buffer_view() {
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_TYPE"),
            "bytes must be an ArrayBufferView",
        ));
    }
    let view = bytes.cast::<v8::ArrayBufferView>();
    let length = view.byte_length();
    if length == 0 {
        // `data()` is null for empty and detached backing stores;
        // `from_raw_parts(null, 0)` is undefined behaviour, and Node v26
        // accepts an empty export as a no-op.
        return Ok(());
    }
    if length > len {
        return Err(op_error(FfiError::OutOfRange(format!(
            "The value of \"len\" is out of range. It must be >= {length}. Received {len}"
        ))));
    }
    let data = view.data() as *const u8;
    if data.is_null() {
        return Err(op_error(FfiError::InvalidPointer));
    }
    // SAFETY: `data`/`length` describe the live V8 backing store for this view.
    let slice = unsafe { std::slice::from_raw_parts(data, length) };
    runtime.export_bytes(pointer, slice).map_err(op_error)
}

#[op2]
pub(crate) fn op_node_ffi_to_string<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    #[bigint] pointer: u64,
    max_len: f64,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let max_len = checked_usize(max_len, "maxLen")?;
    match runtime(state)?
        .to_string(pointer, max_len)
        .map_err(op_error)?
    {
        Some(value) => match v8::String::new(scope, &value) {
            Some(value) => Ok(value.into()),
            None => Ok(v8::undefined(scope).into()),
        },
        None => Ok(v8::null(scope).into()),
    }
}

extern "C" fn ffi_empty_deleter(
    _data: *mut std::ffi::c_void,
    _length: usize,
    _deleter_data: *mut std::ffi::c_void,
) {
}

#[op2]
pub(crate) fn op_node_ffi_to_array_buffer<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    #[bigint] pointer: u64,
    length: f64,
    copy: bool,
) -> Result<v8::Local<'s, v8::ArrayBuffer>, NodeOpError> {
    let length = checked_usize(length, "length")?;
    let runtime = runtime(state)?;
    if length == 0 {
        // Match Node v26: an empty transfer produces an empty ArrayBuffer even
        // for the null pointer.
        return Ok(v8::ArrayBuffer::new(scope, 0));
    }
    if copy {
        let bytes = runtime.read_bytes(pointer, length).map_err(op_error)?;
        let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
        Ok(v8::ArrayBuffer::with_backing_store(scope, &store))
    } else {
        if pointer == 0 {
            return Err(op_error(FfiError::InvalidPointer));
        }
        if length > vaeljs_ffi::MAX_TRANSFER_BYTES {
            return Err(op_error(FfiError::OutOfRange(format!(
                "The requested length exceeds the {} byte FFI transfer limit",
                vaeljs_ffi::MAX_TRANSFER_BYTES
            ))));
        }
        // SAFETY: the caller explicitly requested a zero-copy view and is
        // responsible for keeping the native allocation alive.
        let store = unsafe {
            v8::ArrayBuffer::new_backing_store_from_ptr(
                pointer as usize as *mut std::ffi::c_void,
                length,
                ffi_empty_deleter,
                std::ptr::null_mut(),
            )
        }
        .make_shared();
        Ok(v8::ArrayBuffer::with_backing_store(scope, &store))
    }
}

#[op2]
pub(crate) fn op_node_ffi_get_raw_pointer<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    source: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::BigInt>, NodeOpError> {
    // Raw heap addresses must never leak to code paths that `--allow-remote`
    // and `with_allow_ffi(false)` are supposed to confine.
    runtime(state)?.check_access().map_err(op_error)?;
    let pointer = if source.is_array_buffer() {
        source
            .cast::<v8::ArrayBuffer>()
            .data()
            .map_or(0, |data| data.as_ptr() as usize as u64)
    } else if source.is_array_buffer_view() {
        source.cast::<v8::ArrayBufferView>().data() as usize as u64
    } else if source.is_shared_array_buffer() {
        source
            .cast::<v8::SharedArrayBuffer>()
            .get_backing_store()
            .data()
            .map_or(0, |data| data.as_ptr() as usize as u64)
    } else {
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_TYPE"),
            "The first argument must be a Buffer, ArrayBuffer, SharedArrayBuffer, or ArrayBufferView",
        ));
    };
    Ok(v8::BigInt::new_from_u64(scope, pointer))
}

#[op2]
pub(crate) fn op_node_ffi_register_callback<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    #[bigint] owner: u64,
    #[serde] argument_types: Vec<String>,
    #[string] return_type: &str,
    function: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::BigInt>, NodeOpError> {
    if !function.is_function() {
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_TYPE"),
            "Second argument must be a function",
        ));
    }
    let signatures_rc = {
        let ffi_state = state
            .try_borrow::<FfiState>()
            .ok_or_else(|| NodeOpError::new("Error", None, "node:ffi is not initialized"))?;
        Rc::clone(&ffi_state.signatures)
    };
    let signature = cached_signature(&signatures_rc, &argument_types, return_type)?;
    let function = function.cast::<v8::Function>();
    let state = state
        .try_borrow::<FfiState>()
        .ok_or_else(|| NodeOpError::new("Error", None, "node:ffi is not initialized"))?;
    let isolate = {
        let isolate: &v8::Isolate = scope;
        unsafe { isolate.as_raw_isolate_ptr() }
    };
    let context = v8::Global::new(scope, scope.get_current_context());
    let function = v8::Global::new(scope, function);
    let callback_signature = (*signature).clone();
    let handler = Box::new(move |args: &[FfiValue]| {
        invoke_v8_callback(isolate, &context, &function, &callback_signature, args)
    });
    let pointer = state
        .runtime
        .register_callback(Some(owner), (*signature).clone(), handler)
        .map_err(op_error)?;
    Ok(v8::BigInt::new_from_u64(scope, pointer))
}

fn invoke_v8_callback(
    isolate_ptr: v8::UnsafeRawIsolatePtr,
    context: &v8::Global<v8::Context>,
    function: &v8::Global<v8::Function>,
    signature: &FfiSignature,
    arguments: &[FfiValue],
) -> Result<FfiValue, FfiError> {
    let mut raw = isolate_ptr;
    // SAFETY: the callback trampoline only invokes this closure after checking
    // that the current thread owns the isolate.
    let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(&mut raw) };
    // SAFETY: this is a callback entered from native code on the isolate
    // thread, the documented use of `CallbackScope`.
    let mut storage = unsafe { v8::CallbackScope::new(isolate) };
    let mut pin = unsafe { std::pin::Pin::new_unchecked(&mut storage) };
    let scope = &mut pin.as_mut().init();
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    let function = v8::Local::new(scope, function);
    let receiver = v8::undefined(scope);
    let mut argv = Vec::with_capacity(signature.arguments.len());
    for (ty, value) in signature.arguments.iter().copied().zip(arguments) {
        argv.push(ffi_value_to_v8(scope, ty, *value));
    }
    let Some(result) = function.call(scope, receiver.into(), &argv) else {
        if scope.has_caught() {
            scope.reset();
        }
        return Err(FfiError::CallFailed(
            "JavaScript FFI callback threw an exception".to_owned(),
        ));
    };
    if scope.has_caught() {
        scope.reset();
        return Err(FfiError::CallFailed(
            "JavaScript FFI callback threw an exception".to_owned(),
        ));
    }
    v8_return_to_ffi(scope, signature.return_type, result)
}

fn v8_return_to_ffi(
    scope: &mut v8::PinScope<'_, '_>,
    ty: FfiType,
    value: v8::Local<'_, v8::Value>,
) -> Result<FfiValue, FfiError> {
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
            } else if value.is_big_int() {
                let (pointer, lossless) = value.to_big_int(scope).ok_or_else(invalid)?.u64_value();
                if !lossless {
                    return Err(invalid());
                }
                Ok(FfiValue::Pointer(pointer))
            } else {
                Err(invalid())
            }
        }
        FfiType::Bool => Ok(FfiValue::Bool(value.boolean_value(scope))),
        FfiType::Char | FfiType::Int8 | FfiType::Int16 | FfiType::Int32 | FfiType::Int64 => {
            if value.is_big_int() {
                let (number, lossless) = value.to_big_int(scope).ok_or_else(invalid)?.i64_value();
                if !lossless {
                    return Err(invalid());
                }
                Ok(FfiValue::I64(number))
            } else {
                value
                    .integer_value(scope)
                    .map(FfiValue::I64)
                    .ok_or_else(invalid)
            }
        }
        FfiType::Uint8 | FfiType::Uint16 | FfiType::Uint32 | FfiType::Uint64 => {
            if value.is_big_int() {
                let (number, lossless) = value.to_big_int(scope).ok_or_else(invalid)?.u64_value();
                if !lossless {
                    return Err(invalid());
                }
                Ok(FfiValue::U64(number))
            } else {
                value
                    .integer_value(scope)
                    .and_then(|number| u64::try_from(number).ok())
                    .map(FfiValue::U64)
                    .ok_or_else(invalid)
            }
        }
        FfiType::Float | FfiType::Float32 | FfiType::Double | FfiType::Float64 => value
            .number_value(scope)
            .map(FfiValue::F64)
            .ok_or_else(invalid),
    }
}

#[op2(fast)]
pub(crate) fn op_node_ffi_unregister_callback(
    state: &OpState,
    #[bigint] pointer: u64,
) -> Result<(), NodeOpError> {
    let state = state
        .try_borrow::<FfiState>()
        .ok_or_else(|| NodeOpError::new("Error", None, "node:ffi is not initialized"))?;
    state
        .runtime
        .unregister_callback(pointer)
        .map_err(op_error)?;
    state.refs.borrow_mut().release(pointer);
    Ok(())
}

#[op2(fast)]
pub(crate) fn op_node_ffi_callback_check(
    state: &OpState,
    #[bigint] pointer: u64,
) -> Result<(), NodeOpError> {
    let runtime = runtime(state)?;
    if runtime.callback_ref_count(pointer).is_none() {
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_VALUE"),
            "Callback not found",
        ));
    }
    Ok(())
}

#[op2]
pub(crate) async fn op_node_ffi_callback_ref(
    state: Rc<RefCell<OpState>>,
    #[bigint] pointer: u64,
) -> Result<(), NodeOpError> {
    let (entry, fresh) = {
        let state = state.borrow();
        let state = state
            .try_borrow::<FfiState>()
            .ok_or_else(|| NodeOpError::new("Error", None, "node:ffi is not initialized"))?;
        let mut refs = state.refs.borrow_mut();
        let fresh = !refs.contains(pointer);
        if fresh {
            state
                .runtime
                .set_callback_ref(pointer, true)
                .map_err(op_error)?;
        }
        (refs.retain(pointer), fresh)
    };
    let _ = fresh;
    if entry.cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    let notified = entry.notify.notified();
    if entry.cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    notified.await;
    Ok(())
}

#[op2(fast)]
pub(crate) fn op_node_ffi_callback_unref(
    state: &OpState,
    #[bigint] pointer: u64,
) -> Result<(), NodeOpError> {
    let state = state
        .try_borrow::<FfiState>()
        .ok_or_else(|| NodeOpError::new("Error", None, "node:ffi is not initialized"))?;
    state
        .runtime
        .set_callback_ref(pointer, false)
        .map_err(op_error)?;
    state.refs.borrow_mut().release(pointer);
    Ok(())
}

fn checked_u64(value: f64, name: &str) -> Result<u64, NodeOpError> {
    if !value.is_finite() || value < 0.0 || value.fract() != 0.0 {
        return Err(NodeOpError::new(
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            format!("The {name} must be a non-negative integer"),
        ));
    }
    // Reject integers outside the range JavaScript can represent exactly
    // instead of silently saturating (for example `1e30`).
    if value > 9_007_199_254_740_991.0 {
        return Err(NodeOpError::new(
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            format!("The {name} must be a safe integer"),
        ));
    }
    Ok(value as u64)
}

fn checked_usize(value: f64, name: &str) -> Result<usize, NodeOpError> {
    let value = checked_u64(value, name)?;
    usize::try_from(value).map_err(|_| {
        NodeOpError::new(
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            format!("The {name} is too large"),
        )
    })
}
