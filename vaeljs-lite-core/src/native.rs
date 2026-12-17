//! Shared QuickJS C-API helpers for native `vael:crypto`, `vael:fs`, and
//! `vael:ssh` bindings.
//!
//! Provides prototype-safe error construction (`JS_NewError` +
//! `[[DefineOwnProperty]]`), native `JS_FreezeObject`, strict plain-object
//! option parsing, and resizable-`ArrayBuffer`-aware `Uint8Array` reading.

use std::mem::MaybeUninit;

#[cfg(any(
    feature = "vael-archive",
    feature = "vael-keepass",
    feature = "vael-crypto",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fs",
    all(feature = "vael-win32", not(target_arch = "wasm32")),
    feature = "node-compat"
))]
use rquickjs::Array;
use rquickjs::TypedArray;
use rquickjs::{
    Ctx, Exception, Function, Object, Promise, Result, String as JsString, Value, object::Property,
    qjs,
};

#[cfg_attr(
    not(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-html",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades",
                feature = "vael-unix"
            )
        )
    )),
    allow(dead_code)
)]
struct PropertyEnumGuard {
    raw: *mut qjs::JSContext,
    tab: *mut qjs::JSPropertyEnum,
    len: u32,
}

impl Drop for PropertyEnumGuard {
    fn drop(&mut self) {
        if !self.tab.is_null() {
            // SAFETY: `tab` and `len` were returned by `JS_GetOwnPropertyNames`
            // on the active `JSContext`.
            unsafe { qjs::JS_FreePropertyEnum(self.raw, self.tab, self.len) };
        }
    }
}

/// Sets `object`'s internal `[[Prototype]]` to `null`.
#[allow(dead_code)]
pub(super) fn set_null_proto<'js>(ctx: &Ctx<'js>, object: &Object<'js>) -> Result<()> {
    let rc = unsafe { qjs::JS_SetPrototype(ctx.as_raw().as_ptr(), object.as_raw(), qjs::JS_NULL) };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

/// Allocates a new ECMAScript object with `null` `[[Prototype]]` via
/// `JS_NewObjectProto(ctx, JS_NULL)`, bypassing `Object.prototype`.
#[allow(dead_code)]
pub(super) fn new_null_proto_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let raw = ctx.as_raw().as_ptr();
    let val_raw = unsafe { qjs::JS_NewObjectProto(raw, qjs::JS_NULL) };
    if unsafe { qjs::JS_IsException(val_raw) } {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    let val = unsafe { Value::from_raw(ctx.clone(), val_raw) };
    val.into_object().ok_or(rquickjs::Error::Unknown)
}

/// Defines an own indexed data property via `JS_DefinePropertyValueUint32`.
///
/// Indexed `Array.prototype` setters are not invoked. QuickJS updates array
/// `length` when `index` is at or past the current length.
#[allow(dead_code)]
pub(super) fn define_own_index<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    index: u32,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    let js_val = value.into_js(ctx)?;
    let raw = ctx.as_raw().as_ptr();
    // SAFETY: `raw` is the live context for `ctx`; `object` and `js_val` are
    // values of that context. `JS_DefinePropertyValueUint32` takes ownership of
    // the duplicated reference and defines an own element without prototype traps.
    let rc = unsafe {
        qjs::JS_DefinePropertyValueUint32(
            raw,
            object.as_raw(),
            index,
            qjs::JS_DupValue(raw, js_val.as_raw()),
            qjs::JS_PROP_C_W_E as i32,
        )
    };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

/// Defines an own enumerable, writable, configurable data property on `object`
/// via `JS_DefinePropertyValueStr`, never invoking prototype setters.
#[allow(dead_code)]
pub(super) fn define_own_prop<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    let c_key = std::ffi::CString::new(name).map_err(|_| rquickjs::Error::Unknown)?;
    let js_val = value.into_js(ctx)?;
    let raw = ctx.as_raw().as_ptr();
    let rc = unsafe {
        qjs::JS_DefinePropertyValueStr(
            raw,
            object.as_raw(),
            c_key.as_ptr(),
            qjs::JS_DupValue(raw, js_val.as_raw()),
            qjs::JS_PROP_C_W_E as i32,
        )
    };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

/// Defines an own named, length-tagged native function property on `object` via
/// `JS_DefinePropertyValueStr`, never invoking prototype setters.
#[allow(dead_code)]
pub(super) fn define_own_method<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    func: Function<'js>,
    length: usize,
) -> Result<()> {
    let func = func.with_name(name)?.with_length(length)?;
    define_own_prop(ctx, object, name, func)
}

/// Freezes `object` using QuickJS's native `JS_FreezeObject` without
/// consulting `globalThis.Object.freeze`.
#[cfg_attr(
    not(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-dotenv",
        feature = "vael-env",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-html",
        feature = "vael-os",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "node-compat",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-freebsd",
                feature = "vael-linux",
                feature = "vael-os-facades",
                feature = "vael-unix"
            )
        )
    )),
    allow(dead_code)
)]
pub(super) fn freeze_native<'js>(ctx: &Ctx<'js>, object: &Object<'js>) -> Result<()> {
    let rc = unsafe { qjs::JS_FreezeObject(ctx.as_raw().as_ptr(), object.as_raw()) };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

/// Returns the internal `[[Prototype]]` of `val` via `JS_GetPrototype`.
pub(super) fn get_prototype<'js>(ctx: &Ctx<'js>, val: qjs::JSValue) -> Result<Value<'js>> {
    let proto_raw = unsafe { qjs::JS_GetPrototype(ctx.as_raw().as_ptr(), val) };
    if unsafe { qjs::JS_IsException(proto_raw) } {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), proto_raw) })
}

/// Reads an own data property from `object` without walking the prototype
/// chain or invoking getters/proxy traps.
///
/// Returns `Ok(None)` when the property is absent, or `Err(TypeError)` when
/// the own property is an accessor.
#[cfg(any(
    feature = "vael-crypto",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "node-compat"
))]
#[cfg_attr(
    not(any(feature = "vael-crypto", feature = "vael-exec")),
    allow(dead_code)
)]
pub(super) fn own_data_property<'js>(
    ctx: &Ctx<'js>,
    object: qjs::JSValue,
    name: &std::ffi::CStr,
    accessor_msg: &str,
) -> Result<Option<Value<'js>>> {
    let raw = ctx.as_raw().as_ptr();
    let atom = unsafe { qjs::JS_NewAtom(raw, name.as_ptr()) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(rquickjs::Error::Unknown);
    }
    own_data_property_by_atom(ctx, object, atom, accessor_msg)
}

/// Reads an own array element data property at `index` without walking
/// `Array.prototype` or invoking getters/proxy traps.
#[cfg(any(
    feature = "vael-archive",
    feature = "vael-keepass",
    feature = "vael-crypto",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fs",
    all(feature = "vael-win32", not(target_arch = "wasm32")),
    feature = "node-compat"
))]
pub(super) fn own_array_element<'js>(
    ctx: &Ctx<'js>,
    array: &Array<'js>,
    index: u32,
    accessor_msg: &str,
) -> Result<Option<Value<'js>>> {
    let raw = ctx.as_raw().as_ptr();
    let atom = unsafe { qjs::JS_NewAtomUInt32(raw, index) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(rquickjs::Error::Unknown);
    }
    own_data_property_by_atom(ctx, array.as_raw(), atom, accessor_msg)
}

/// Reads an own data property keyed by `key` from `object` without walking
/// the prototype chain or invoking getters/proxy traps.
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) fn own_data_property_by_value<'js>(
    ctx: &Ctx<'js>,
    object: qjs::JSValue,
    key: &Value<'js>,
    accessor_msg: &str,
) -> Result<Option<Value<'js>>> {
    let raw = ctx.as_raw().as_ptr();
    let atom = unsafe { qjs::JS_ValueToAtom(raw, key.as_raw()) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(rquickjs::Error::Unknown);
    }
    own_data_property_by_atom(ctx, object, atom, accessor_msg)
}

#[cfg(any(
    feature = "vael-archive",
    feature = "vael-keepass",
    feature = "vael-crypto",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fs",
    all(feature = "vael-win32", not(target_arch = "wasm32")),
    feature = "node-compat"
))]
fn own_data_property_by_atom<'js>(
    ctx: &Ctx<'js>,
    object: qjs::JSValue,
    atom: qjs::JSAtom,
    accessor_msg: &str,
) -> Result<Option<Value<'js>>> {
    let raw = ctx.as_raw().as_ptr();
    let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
    let found = unsafe { qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), object, atom) };
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    if found < 0 {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(Exception::throw_type(ctx, accessor_msg));
    }
    if found == 0 {
        return Ok(None);
    }
    let desc = unsafe { desc.assume_init() };
    let value = unsafe { Value::from_raw(ctx.clone(), desc.value) };
    let _getter = unsafe { Value::from_raw(ctx.clone(), desc.getter) };
    let _setter = unsafe { Value::from_raw(ctx.clone(), desc.setter) };
    if (desc.flags as u32 & qjs::JS_PROP_GETSET) != 0 {
        return Err(Exception::throw_type(ctx, accessor_msg));
    }
    Ok(Some(value))
}

/// Reads an own getter function from `object` without invoking user traps.
pub(super) fn own_getter<'js>(
    ctx: &Ctx<'js>,
    object: qjs::JSValue,
    name: &std::ffi::CStr,
) -> Result<Function<'js>> {
    let raw = ctx.as_raw().as_ptr();
    let atom = unsafe { qjs::JS_NewAtom(raw, name.as_ptr()) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(rquickjs::Error::Unknown);
    }
    let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
    let found = unsafe { qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), object, atom) };
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    if found <= 0 {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(rquickjs::Error::Unknown);
    }
    let desc = unsafe { desc.assume_init() };
    let _value = unsafe { Value::from_raw(ctx.clone(), desc.value) };
    let getter = unsafe { Value::from_raw(ctx.clone(), desc.getter) };
    let _setter = unsafe { Value::from_raw(ctx.clone(), desc.setter) };
    if (desc.flags as u32 & qjs::JS_PROP_GETSET) == 0 {
        return Err(rquickjs::Error::Unknown);
    }
    getter.into_function().ok_or(rquickjs::Error::Unknown)
}

/// Creates an intrinsic `Error` value with own data properties `message`,
/// `code`, and optional `name` defined via `[[DefineOwnProperty]]` so hostile
/// setters on `Error.prototype` or `Object.prototype` cannot intercept them.
#[cfg_attr(
    not(any(
        feature = "vael-crypto",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-ssh",
        feature = "vael-template",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "node-compat",
        all(feature = "vael-os", not(target_arch = "wasm32"))
    )),
    allow(dead_code)
)]
pub(super) fn make_coded_error<'js>(
    ctx: &Ctx<'js>,
    name: Option<&str>,
    code: &str,
    message: &str,
) -> Result<Value<'js>> {
    let raw = unsafe { qjs::JS_NewError(ctx.as_raw().as_ptr()) };
    if unsafe { qjs::JS_IsException(raw) } {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    let value = unsafe { Value::from_raw(ctx.clone(), raw) };
    let Some(object) = value.into_object() else {
        return Err(rquickjs::Error::Unknown);
    };
    if let Some(name) = name {
        object.prop("name", Property::from(name).writable().configurable())?;
    }
    object.prop("message", Property::from(message).writable().configurable())?;
    object.prop(
        "code",
        Property::from(code).writable().enumerable().configurable(),
    )?;
    Ok(object.into_value())
}

/// Throws an intrinsic `Error` with own data properties `message`, `code`, and
/// optional `name` defined via `[[DefineOwnProperty]]` so hostile setters on
/// `Error.prototype` or `Object.prototype` cannot intercept them.
#[cfg_attr(
    not(any(
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-ssh",
        feature = "vael-template",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "node-compat",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-freebsd",
                feature = "vael-linux",
                feature = "vael-os-facades",
                feature = "vael-unix"
            )
        )
    )),
    allow(dead_code)
)]
pub(super) fn throw_coded_error(
    ctx: &Ctx<'_>,
    name: Option<&str>,
    code: &str,
    message: &str,
) -> rquickjs::Error {
    match make_coded_error(ctx, name, code, message) {
        Ok(err_val) => ctx.throw(err_val),
        Err(err) => err,
    }
}

/// Throws a native `TypeError` with an own data `code` property defined via
/// `[[DefineOwnProperty]]`.
pub(super) fn throw_coded_type_error(ctx: &Ctx<'_>, code: &str, message: &str) -> rquickjs::Error {
    let _ = Exception::throw_type(ctx, message);
    if ctx.has_exception() {
        let exc = ctx.catch();
        if let Some(obj) = exc.as_object() {
            let _ = obj.prop(
                "code",
                Property::from(code).writable().enumerable().configurable(),
            );
        }
        return ctx.throw(exc);
    }
    Exception::throw_type(ctx, message)
}

/// Validates a `Uint8Array` view (including resizable-`ArrayBuffer` views) and
/// passes its live byte slice to `f` without executing JavaScript while the
/// slice is alive.
#[cfg(any(
    feature = "vael-archive",
    feature = "vael-keepass",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fs",
    feature = "virtual-fs",
    all(feature = "vael-os", not(target_arch = "wasm32"))
))]
pub(super) fn with_uint8_array_bytes<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    f: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    with_uint8_array_bytes_ex(
        ctx,
        value,
        type_msg,
        |ctx| Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds"),
        |slice, is_shared| {
            if is_shared {
                return Err(Exception::throw_type(
                    ctx,
                    "SharedArrayBuffer-backed inputs are not supported",
                ));
            }
            f(slice)
        },
    )
}

pub(super) fn with_uint8_array_bytes_non_shared<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    f: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    let resolved = resolve_uint8_array_buffer(ctx, value, type_msg, |ctx| {
        Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds")
    })?;
    if resolved.is_shared {
        return Err(Exception::throw_type(
            ctx,
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    // SAFETY: the resolved view keeps its backing buffer alive, its range is
    // in bounds, and no JavaScript executes while the slice is alive.
    let slice = unsafe {
        &std::slice::from_raw_parts(resolved.ptr, resolved.buf_size)[resolved.offset..resolved.end]
    };
    f(slice)
}

struct ResolvedUint8Buffer<'js> {
    _buf: Value<'js>,
    ptr: *mut u8,
    buf_size: usize,
    offset: usize,
    end: usize,
    is_shared: bool,
}

/// Construct a pristine intrinsic view without consulting caller properties or
/// species. The backing-store root remains live through the native constructor.
#[cfg(any(feature = "vael-fs", feature = "virtual-fs", feature = "vael-fetch"))]
pub(super) fn fs_uint8_alias<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    copy: bool,
) -> Result<Value<'js>> {
    if unsafe { qjs::JS_IsProxy(value.as_raw()) } {
        return Err(Exception::throw_type(ctx, "Expected Uint8Array"));
    }
    let view = resolve_uint8_array_buffer(ctx, value, "Expected Uint8Array", |ctx| {
        Exception::throw_type(ctx, "Detached or out of bounds buffer")
    })?;
    if view.is_shared {
        return Err(Exception::throw_type(ctx, "Shared buffer unsupported"));
    }
    if copy {
        // SAFETY: validated range, no JS runs while borrowed.
        let data =
            unsafe { &std::slice::from_raw_parts(view.ptr, view.buf_size)[view.offset..view.end] };
        return Ok(TypedArray::new_copy(ctx.clone(), data)?.into_value());
    }
    let mut args = [
        view._buf.as_raw(),
        Value::new_float(ctx.clone(), view.offset as f64).as_raw(),
        Value::new_float(ctx.clone(), (view.end - view.offset) as f64).as_raw(),
    ];
    // SAFETY: borrowed arguments are rooted above; constructor consumes none.
    let raw = unsafe {
        qjs::JS_NewTypedArray(
            ctx.as_raw().as_ptr(),
            3,
            args.as_mut_ptr(),
            qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8,
        )
    };
    if unsafe { qjs::JS_IsException(raw) } {
        return Err(rquickjs::Error::Exception);
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

fn resolve_uint8_array_buffer<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    on_detached_or_oob: impl Fn(&Ctx<'js>) -> rquickjs::Error,
) -> Result<ResolvedUint8Buffer<'js>> {
    let Ok(ta) = TypedArray::<u8>::from_value(value.clone()) else {
        return Err(Exception::throw_type(ctx, type_msg));
    };
    let raw_ctx = ctx.as_raw().as_ptr();
    let mut byte_offset: qjs::size_t = 0;
    let buf_raw = unsafe {
        qjs::JS_GetTypedArrayBuffer(
            raw_ctx,
            ta.as_value().as_raw(),
            &mut byte_offset,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if unsafe { qjs::JS_IsException(buf_raw) } {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(on_detached_or_oob(ctx));
    }
    let buf = unsafe { Value::from_raw(ctx.clone(), buf_raw) };

    let is_shared = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .shared_array_buffer_class_id
            .is_some_and(|sab_id| unsafe { qjs::JS_GetClassID(buf.as_raw()) } == sab_id)
    };

    let byte_length_getter = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .typed_array_byte_length
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    let live_len_val: Value<'js> =
        byte_length_getter.call((rquickjs::function::This(ta.clone()),))?;
    let live_len = live_len_val
        .as_number()
        .filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0)
        .map(|n| n as usize)
        .ok_or_else(|| on_detached_or_oob(ctx))?;

    let offset = byte_offset as usize;
    let end = offset
        .checked_add(live_len)
        .ok_or_else(|| on_detached_or_oob(ctx))?;
    let mut buf_size: qjs::size_t = 0;
    let buf_ptr = unsafe { qjs::JS_GetArrayBuffer(raw_ctx, &mut buf_size, buf.as_raw()) };
    if buf_ptr.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(on_detached_or_oob(ctx));
    }
    let buf_size = buf_size as usize;
    if end > buf_size {
        return Err(on_detached_or_oob(ctx));
    }
    Ok(ResolvedUint8Buffer {
        _buf: buf,
        ptr: buf_ptr,
        buf_size,
        offset,
        end,
        is_shared,
    })
}

/// Validates a `Uint8Array` view (including resizable-`ArrayBuffer` views),
/// reports detached/OOB views via `on_detached_or_oob`, and passes its live
/// byte slice and `is_shared` flag (`SharedArrayBuffer`-backed) to `f` without
/// executing JavaScript while the slice is alive.
#[cfg(any(
    feature = "vael-archive",
    feature = "vael-keepass",
    feature = "vael-crypto",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fs",
    feature = "virtual-fs",
    all(feature = "vael-os", not(target_arch = "wasm32"))
))]
pub(super) fn with_uint8_array_bytes_ex<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    on_detached_or_oob: impl Fn(&Ctx<'js>) -> rquickjs::Error,
    f: impl FnOnce(&[u8], bool) -> Result<T>,
) -> Result<T> {
    let resolved = resolve_uint8_array_buffer(ctx, value, type_msg, on_detached_or_oob)?;
    if resolved.is_shared {
        // Do not form a native slice over shared memory. Callers observe
        // `is_shared` and must reject before reading bytes.
        return f(&[], true);
    }
    // SAFETY: `resolved.ptr` is valid for `resolved.buf_size` bytes, `resolved.end <= resolved.buf_size`,
    // the view is not shared, and no JavaScript executes while `slice` is alive.
    let slice = unsafe {
        &std::slice::from_raw_parts(resolved.ptr, resolved.buf_size)[resolved.offset..resolved.end]
    };
    f(slice, false)
}

/// Validates a `Uint8Array` view (including resizable-`ArrayBuffer` views) and
/// passes its live mutable byte slice to `f` without executing JavaScript while
/// the slice is alive.
#[cfg(feature = "node-compat")]
pub(super) fn with_uint8_array_bytes_mut<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    f: impl FnOnce(&mut [u8]) -> Result<T>,
) -> Result<T> {
    let resolved = resolve_uint8_array_buffer(ctx, value, type_msg, |ctx| {
        Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds")
    })?;
    if resolved.is_shared {
        return Err(Exception::throw_type(
            ctx,
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    // SAFETY: `resolved.ptr` is valid for `resolved.buf_size` bytes, `resolved.end <= resolved.buf_size`,
    // QuickJS is single-threaded here, and no JavaScript executes while `slice` is alive.
    let slice = unsafe {
        &mut std::slice::from_raw_parts_mut(resolved.ptr, resolved.buf_size)
            [resolved.offset..resolved.end]
    };
    f(slice)
}

/// Validates that `value` (when `Some` and not `undefined`) is a plain object
/// with no proxies, symbols, non-enumerable properties, or accessors, and
/// passes each own enumerable string property to `on_field`.
#[cfg_attr(
    not(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-html",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades",
                feature = "vael-unix"
            )
        )
    )),
    allow(dead_code)
)]
pub(super) fn parse_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    mut on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    parse_options_raw_keys(
        ctx,
        value,
        type_msg,
        |ctx, key_val, _key_utf16, field_val| {
            let key = match JsString::from_value(key_val.clone()).and_then(|s| s.to_string()) {
                Ok(key) => key,
                Err(_) => {
                    // Preserve a pending QuickJS exception (e.g. a throwing
                    // getter/toString): propagate the exact error instead of
                    // masking it behind a generic TypeError.
                    if ctx.has_exception() {
                        return Err(rquickjs::Error::Exception);
                    }
                    return Err(Exception::throw_type(ctx, type_msg));
                }
            };
            on_field(ctx, &key, field_val)
        },
    )
}

/// Like [`parse_options`], but hands each property key to the callback as
/// the still-in-QuickJS atom `Value` together with its pre-copy UTF-16
/// length (`None` when the key is not a string), WITHOUT converting the
/// key to a Rust `String` first. Budgeted callers (header/query record
/// parsing) can therefore reject an oversized key and reserve the
/// transcode peak BEFORE any copy allocates; the atom value is freed
/// cleanly when the callback returns. The descriptor validation
/// (plain object, no symbols/non-enumerable/accessors) is identical to
/// [`parse_options`].
#[cfg_attr(
    not(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-html",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades",
                feature = "vael-unix"
            )
        )
    )),
    allow(dead_code)
)]
pub(super) fn parse_options_raw_keys<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    mut on_field: impl FnMut(&Ctx<'js>, &Value<'js>, Option<usize>, &Value<'js>) -> Result<()>,
) -> Result<()> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.is_undefined() {
        return Ok(());
    }
    let raw = ctx.as_raw().as_ptr();
    if !value.is_object()
        || value.is_proxy()
        || unsafe { qjs::JS_IsArray(value.as_raw()) }
        || unsafe { qjs::JS_IsFunction(raw, value.as_raw()) }
    {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    // Class identity, not the prototype chain. Mutating an exotic object's
    // prototype to `Object.prototype` or `null` must not make it a plain
    // options object. A genuine object (including one with a null prototype)
    // still has the intrinsic object class id.
    let plain_for_class = Object::new(ctx.clone())?;
    let expected_class = unsafe { qjs::JS_GetClassID(plain_for_class.as_raw()) };
    let actual_class = unsafe { qjs::JS_GetClassID(value.as_raw()) };
    if actual_class != expected_class {
        return Err(Exception::throw_type(ctx, type_msg));
    }

    let proto = get_prototype(ctx, value.as_raw())?;
    let plain = Object::new(ctx.clone())?;
    let plain_proto = get_prototype(ctx, plain.as_raw())?;
    if !proto.is_null() && proto != plain_proto {
        return Err(Exception::throw_type(ctx, type_msg));
    }

    let mut tab: *mut qjs::JSPropertyEnum = std::ptr::null_mut();
    let mut len: u32 = 0;
    let flags = (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_SYMBOL_MASK) as std::ffi::c_int;
    let rc = unsafe { qjs::JS_GetOwnPropertyNames(raw, &mut tab, &mut len, value.as_raw(), flags) };
    let _guard = PropertyEnumGuard { raw, tab, len };
    if rc < 0 {
        // Preserve any pending QuickJS exception exactly; never clear it
        // and mask it behind a generic TypeError.
        if ctx.has_exception() {
            return Err(rquickjs::Error::Exception);
        }
        return Err(Exception::throw_type(ctx, type_msg));
    }

    for i in 0..len {
        let atom = unsafe { (*tab.add(i as usize)).atom };
        let raw_atom = unsafe { qjs::JS_AtomToValue(raw, atom) };
        // A failed atom conversion leaves a pending QuickJS exception:
        // surface it immediately instead of letting the descriptor lookup
        // or conversion mask it behind a later generic error.
        if unsafe { qjs::JS_IsException(raw_atom) } || ctx.has_exception() {
            return Err(rquickjs::Error::Exception);
        }
        let atom_val = unsafe { Value::from_raw(ctx.clone(), raw_atom) };
        if atom_val.is_symbol() {
            return Err(Exception::throw_type(
                ctx,
                "options must not contain symbol properties",
            ));
        }

        let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
        let found = unsafe { qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), value.as_raw(), atom) };
        if found <= 0 {
            if ctx.has_exception() {
                return Err(rquickjs::Error::Exception);
            }
            return Err(Exception::throw_type(ctx, type_msg));
        }
        let desc = unsafe { desc.assume_init() };
        // Own the descriptor JSValues so they are freed on every exit path.
        let field_val = unsafe { Value::from_raw(ctx.clone(), desc.value) };
        let _getter = unsafe { Value::from_raw(ctx.clone(), desc.getter) };
        let _setter = unsafe { Value::from_raw(ctx.clone(), desc.setter) };

        if (desc.flags as u32 & qjs::JS_PROP_ENUMERABLE) == 0 {
            return Err(Exception::throw_type(
                ctx,
                "options must not contain non-enumerable properties",
            ));
        }
        if (desc.flags as u32 & qjs::JS_PROP_GETSET) != 0 {
            return Err(Exception::throw_type(
                ctx,
                "options must not contain accessor properties",
            ));
        }
        // Pre-copy UTF-16 length of the still-in-QuickJS key (no Rust
        // copy yet): budgeted callers reject/reserve against this
        // before converting. A length lookup exception surfaces as
        // `None` here; the callback's own conversion path (or the
        // `parse_options` wrapper) preserves pending exceptions.
        let key_utf16_len = raw_js_string_utf16_len(ctx, atom_val.as_raw());
        on_field(ctx, &atom_val, key_utf16_len, &field_val)?;
    }
    Ok(())
}

/// Runs `f` and wraps any thrown QuickJS JS exception into an immediately
/// rejected `Promise`, matching JS `async function` validation semantics.
#[cfg_attr(
    not(any(
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-freebsd",
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades",
                feature = "vael-unix"
            )
        )
    )),
    allow(dead_code)
)]
pub(super) fn catch_to_rejected_promise<'js>(
    ctx: &Ctx<'js>,
    f: impl FnOnce(&Ctx<'js>) -> Result<Value<'js>>,
) -> Result<Value<'js>> {
    match f(ctx) {
        Ok(val) => Ok(val),
        Err(rquickjs::Error::Exception) if ctx.has_exception() => {
            let exc = ctx.catch();
            let (promise, _, reject) = Promise::new(ctx)?;
            let _ = reject.call::<_, Value<'js>>((exc,))?;
            Ok(promise.into_value())
        }
        Err(err) => Err(err),
    }
}

/// Returns an immediately resolved QuickJS `Promise` holding `value`.
#[cfg_attr(
    not(any(feature = "vael-exec", feature = "vael-ssh")),
    allow(dead_code)
)]
pub(super) fn resolved_promise<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Value<'js>> {
    let (promise, resolve, _) = Promise::new(ctx)?;
    let _ = resolve.call::<_, Value<'js>>((value,))?;
    Ok(promise.into_value())
}

#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(super) fn is_date(val: &Value<'_>) -> bool {
    !val.is_proxy() && unsafe { qjs::JS_IsDate(val.as_raw()) }
}

#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(super) fn is_uint8_array(val: &Value<'_>) -> bool {
    !val.is_proxy() && TypedArray::<u8>::from_value(val.clone()).is_ok()
}

#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(super) fn is_plain_object_class<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<bool> {
    if val.is_proxy()
        || val.is_array()
        || val.is_function()
        || val.is_error()
        || val.is_promise()
        || is_date(val)
        || is_uint8_array(val)
    {
        return Ok(false);
    }
    let plain = Object::new(ctx.clone())?;
    let expected = unsafe { qjs::JS_GetClassID(plain.as_raw()) };
    let actual = unsafe { qjs::JS_GetClassID(val.as_raw()) };
    Ok(actual == expected)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum BoundedStringError {
    NotString,
    TooLarge,
    Engine,
}

#[allow(dead_code)]
fn raw_js_string_utf16_len(ctx: &Ctx<'_>, raw_val: qjs::JSValue) -> Option<usize> {
    if unsafe { !qjs::JS_IsString(raw_val) } {
        return None;
    }
    let raw = unsafe {
        qjs::JS_GetProperty(
            ctx.as_raw().as_ptr(),
            raw_val,
            qjs::JS_ATOM_length as qjs::JSAtom,
        )
    };
    if unsafe { qjs::JS_IsException(raw) } {
        let _ = ctx.catch();
        return None;
    }
    let length = unsafe { Value::from_raw(ctx.clone(), raw) };
    length
        .as_int()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| {
            length
                .as_number()
                .filter(|n| n.is_finite() && *n >= 0.0 && *n <= usize::MAX as f64)
                .map(|n| n as usize)
        })
}

/// Returns the UTF-16 code-unit length of a primitive string without copying it
/// into Rust. Since every UTF-8 encoding uses at least as many UTF-8 bytes as
/// UTF-16 code units, callers can reject oversized inputs before allocating a
/// Rust `String`.
#[allow(dead_code)]
pub(super) fn js_string_utf16_len<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Option<usize> {
    raw_js_string_utf16_len(ctx, value.as_raw())
}

#[allow(dead_code)]
struct Utf16CStringGuard {
    raw_ctx: *mut qjs::JSContext,
    ptr: *const u16,
}

impl Drop for Utf16CStringGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { qjs::JS_FreeCStringUTF16(self.raw_ctx, self.ptr) };
        }
    }
}

/// Converts a JS string primitive to a Rust UTF-8 `String` strictly bounded by
/// `max_bytes`, rejecting oversized UTF-16/UTF-8 strings before allocating past
/// the ceiling.
#[allow(dead_code)]
pub(super) fn js_string_to_bounded_utf8<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    max_bytes: usize,
) -> std::result::Result<String, BoundedStringError> {
    if !value.is_string() {
        return Err(BoundedStringError::NotString);
    }
    let Some(utf16_len) = js_string_utf16_len(ctx, value) else {
        return Err(BoundedStringError::Engine);
    };
    if utf16_len > max_bytes {
        return Err(BoundedStringError::TooLarge);
    }
    let mut length: qjs::size_t = 0;
    let raw_ctx = ctx.as_raw().as_ptr();
    let ptr = unsafe { qjs::JS_ToCStringLenUTF16(raw_ctx, &mut length, value.as_raw()) };
    if ptr.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(BoundedStringError::Engine);
    }
    let _guard = Utf16CStringGuard { raw_ctx, ptr };
    let unit_len = usize::try_from(length).unwrap_or(usize::MAX);
    if unit_len > max_bytes {
        return Err(BoundedStringError::TooLarge);
    }
    // SAFETY: QuickJS returns `length` initialized UTF-16 code units valid
    // until `_guard` drops (`JS_FreeCStringUTF16`).
    let units = unsafe { std::slice::from_raw_parts(ptr, unit_len) };
    let cap = unit_len.saturating_mul(3).min(max_bytes);
    let mut out = String::with_capacity(cap);
    for decoded in std::char::decode_utf16(units.iter().copied()) {
        let ch = decoded.unwrap_or('\u{FFFD}');
        if out.len().saturating_add(ch.len_utf8()) > max_bytes {
            return Err(BoundedStringError::TooLarge);
        }
        out.push(ch);
    }
    Ok(out)
}

/// Extracts a JS string primitive into Rust, truncating past `max_bytes` UTF-8
/// bytes (and summarizing multi-megabyte inputs in O(1) without copying).
#[allow(dead_code)]
pub(super) fn js_string_truncated_utf8(
    ctx: &Ctx<'_>,
    value: qjs::JSValue,
    max_bytes: usize,
    suffix: &str,
) -> Option<String> {
    const MAX_EXTRACT_UTF16_UNITS: usize = 256 * 1024;
    let utf16_len = raw_js_string_utf16_len(ctx, value)?;
    if utf16_len > MAX_EXTRACT_UTF16_UNITS {
        let summary = format!("<truncated string ({utf16_len} UTF-16 units)>");
        if summary.len() <= max_bytes {
            return Some(summary);
        }
        return Some(String::new());
    }
    let mut length: qjs::size_t = 0;
    let raw_ctx = ctx.as_raw().as_ptr();
    let ptr = unsafe { qjs::JS_ToCStringLenUTF16(raw_ctx, &mut length, value) };
    if ptr.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return None;
    }
    let _guard = Utf16CStringGuard { raw_ctx, ptr };
    let unit_len = usize::try_from(length).unwrap_or(0);
    // SAFETY: QuickJS returns `length` initialized UTF-16 code units valid
    // until `_guard` drops (`JS_FreeCStringUTF16`).
    let units = unsafe { std::slice::from_raw_parts(ptr, unit_len) };
    let cutoff = max_bytes.saturating_sub(suffix.len());
    let mut out = String::with_capacity(unit_len.saturating_mul(3).min(max_bytes));
    let mut trunc_len = 0usize;
    let mut truncated = false;
    for decoded in std::char::decode_utf16(units.iter().copied()) {
        let ch = decoded.unwrap_or('\u{FFFD}');
        let next_len = out.len().saturating_add(ch.len_utf8());
        if next_len > max_bytes {
            truncated = true;
            break;
        }
        out.push(ch);
        if out.len() <= cutoff {
            trunc_len = out.len();
        }
    }
    if truncated {
        out.truncate(trunc_len);
        if out.len().saturating_add(suffix.len()) <= max_bytes {
            out.push_str(suffix);
        }
    }
    Some(out)
}
