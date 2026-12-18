//! Shared QuickJS C-API helpers for native `vael:crypto`, `vael:fs`, and
//! `vael:ssh` bindings.
//!
//! Provides prototype-safe error construction (`JS_NewError` +
//! `[[DefineOwnProperty]]`), native `JS_FreezeObject`, strict plain-object
//! option parsing, and resizable-`ArrayBuffer`-aware `Uint8Array` reading.

use std::mem::MaybeUninit;

#[cfg(any(
    feature = "vael-archive",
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

/// Returns `true` iff `object` has an own `then` property of the
/// EXACT anti-thenable shield shape written by `shield_then_obj`:
/// a non-enumerable, non-accessor data property whose value is
/// `undefined`. Decoded plist arrays carry this shield, so the
/// plist array validator must allow it (and reject every other
/// `then`: enumerable, accessor, or non-`undefined`). Reading the
/// descriptor via `JS_GetOwnProperty` never invokes a getter.
/// Returns `false` when no own `then` exists.
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(super) fn is_own_non_enumerable_then_undefined<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
) -> Result<bool> {
    let raw = ctx.as_raw().as_ptr();
    // SAFETY: `raw` is the live context for `ctx`; `object` is a
    // QuickJS object in it (never a Proxy for callers here — the
    // array Proxy check runs first). The atom is created and
    // freed exactly once on every path.
    let atom = unsafe { qjs::JS_NewAtom(raw, c"then".as_ptr()) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(rquickjs::Error::Unknown);
    }
    let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
    let found = unsafe { qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), object.as_raw(), atom) };
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    if found < 0 {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(Exception::throw_type(
            ctx,
            "plist array must not contain extra properties",
        ));
    }
    if found == 0 {
        return Ok(false);
    }
    let desc = unsafe { desc.assume_init() };
    // Own the descriptor JSValues so they are freed on every path.
    let value = unsafe { Value::from_raw(ctx.clone(), desc.value) };
    let _getter = unsafe { Value::from_raw(ctx.clone(), desc.getter) };
    let _setter = unsafe { Value::from_raw(ctx.clone(), desc.setter) };
    Ok((desc.flags as u32 & qjs::JS_PROP_GETSET) == 0
        && (desc.flags as u32 & qjs::JS_PROP_ENUMERABLE) == 0
        && value.is_undefined())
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
    feature = "node-compat",
    feature = "vael-archive",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fs",
    feature = "vael-ssh",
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

/// Resolves and validates BOTH views completely first (brand,
/// non-shared, non-detached, non-out-of-bounds — via
/// `resolve_uint8_array_buffer_no_ptr`, which roots both backing
/// buffers and freezes both ranges without extracting any raw
/// pointer), rejects shared operands, and only then fetches both raw
/// backing-store pointers consecutively before passing their live
/// byte slices to `f` with zero engine calls — and zero JS re-entry —
/// between fetching the pointers and `f` finishing. Zero-length views
/// yield `&[]` without constructing a slice from a possibly-null
/// backing pointer.
#[cfg(feature = "node-compat")]
pub(super) fn with_two_uint8_array_bytes<'js, T>(
    ctx: &Ctx<'js>,
    a: &Value<'js>,
    b: &Value<'js>,
    type_msg: &str,
    f: impl FnOnce(&[u8], &[u8]) -> Result<T>,
) -> Result<T> {
    let on_oob = |ctx: &Ctx<'js>| {
        Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds")
    };
    // Phase 1: validate and root BOTH operands before either raw
    // pointer is extracted.
    let resolved_a = resolve_uint8_array_buffer_no_ptr(ctx, a, type_msg, &on_oob)?;
    let resolved_b = resolve_uint8_array_buffer_no_ptr(ctx, b, type_msg, &on_oob)?;
    if resolved_a.is_shared || resolved_b.is_shared {
        return Err(Exception::throw_type(
            ctx,
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    // Phase 2: fetch both raw pointers consecutively (pure C accessor
    // calls; no JavaScript executes), then compare immediately.
    let (a_ptr, _a_size) = fetch_uint8_buffer_ptr(ctx, &resolved_a, &on_oob)?;
    let (b_ptr, _b_size) = fetch_uint8_buffer_ptr(ctx, &resolved_b, &on_oob)?;
    // SAFETY: both ranges were validated against their backing buffers
    // in phase 1 and re-validated against the fetched sizes in phase
    // 2, both backing buffers stay alive through the rooted buffers
    // in the `ResolvedUint8BufferNoPtr` values, and no JavaScript
    // executes between forming these slices and `f` finishing.
    // Zero-length ranges use `&[]` so a null/empty backing pointer is
    // never dereferenced.
    let slice_of = |resolved: &ResolvedUint8BufferNoPtr<'js>, ptr: *mut u8| -> &[u8] {
        let len = resolved.end - resolved.offset;
        if len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(ptr.add(resolved.offset), len) }
        }
    };
    let a_slice = slice_of(&resolved_a, a_ptr);
    let b_slice = slice_of(&resolved_b, b_ptr);
    f(a_slice, b_slice)
}

/// Failure modes of [`with_uint8_array_bytes_checked`].
#[cfg(feature = "vael-keepass")]
pub(super) enum CheckedBytesError {
    /// A JavaScript exception (wrong type, detached/out-of-bounds,
    /// shared, or resizable backing store).
    Js(rquickjs::Error),
    /// The view's byte length exceeds the caller's pre-copy limit.
    TooLarge,
}

/// Strict `Uint8Array` reader for `vael:keepass`: resolves the view with
/// the bootstrap-captured pristine getters (never ordinary JS property
/// lookups, so a shadowed `buffer` property or a throwing `buffer`
/// getter on the view cannot run), rejects shared and
/// resizable-`ArrayBuffer` backing stores, enforces `max_len` **before**
/// the caller copies any byte, and only then hands the live slice to
/// `f` with zero JavaScript execution while it is alive.
#[cfg(feature = "vael-keepass")]
pub(super) fn with_uint8_array_bytes_checked<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max_len: usize,
    f: impl FnOnce(&[u8]) -> Result<T>,
) -> std::result::Result<T, CheckedBytesError> {
    let resolved = resolve_uint8_array_buffer(ctx, value, type_msg, &|ctx| {
        Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds")
    })
    .map_err(CheckedBytesError::Js)?;
    if resolved.is_shared {
        return Err(CheckedBytesError::Js(Exception::throw_type(
            ctx,
            "SharedArrayBuffer-backed Uint8Array is not supported",
        )));
    }
    if resolved.is_resizable {
        return Err(CheckedBytesError::Js(Exception::throw_type(
            ctx,
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        )));
    }
    // SAFETY: the resolved view keeps its backing buffer alive, its range is
    // in bounds, and no JavaScript executes while the slice is alive.
    let slice = unsafe {
        &std::slice::from_raw_parts(resolved.ptr, resolved.buf_size)[resolved.offset..resolved.end]
    };
    if slice.len() > max_len {
        return Err(CheckedBytesError::TooLarge);
    }
    f(slice).map_err(CheckedBytesError::Js)
}

pub(super) fn with_uint8_array_bytes_non_shared<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    f: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    let resolved = resolve_uint8_array_buffer(ctx, value, type_msg, &|ctx| {
        Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds")
    })?;
    if resolved.is_shared {
        return Err(Exception::throw_type(
            ctx,
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    if resolved.is_resizable {
        return Err(Exception::throw_type(
            ctx,
            "ResizableArrayBuffer-backed Uint8Array is not supported",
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
    is_resizable: bool,
}

/// A fully validated, rooted view whose raw backing-store pointer has
/// NOT been extracted yet. `buf_size` is the buffer's current length
/// as reported by the pristine `byteLength` getter, or `usize::MAX`
/// for shared buffers (whose size is re-validated when the pointer is
/// fetched). See [`resolve_uint8_array_buffer_no_ptr`].
struct ResolvedUint8BufferNoPtr<'js> {
    buf: Value<'js>,
    buf_size: usize,
    offset: usize,
    end: usize,
    is_shared: bool,
    is_resizable: bool,
}

/// Fetches a validated view's raw backing-store pointer via
/// `JS_GetArrayBuffer` (a pure C accessor — no JavaScript executes),
/// re-validating the frozen range against the fetched size. This is
/// the only place a raw pointer is extracted; callers that resolve
/// two operands fetch both pointers consecutively and then compare
/// with zero engine calls in between.
fn fetch_uint8_buffer_ptr<'js>(
    ctx: &Ctx<'js>,
    resolved: &ResolvedUint8BufferNoPtr<'js>,
    on_detached_or_oob: &impl Fn(&Ctx<'js>) -> rquickjs::Error,
) -> Result<(*mut u8, usize)> {
    let mut buf_size: qjs::size_t = 0;
    let ptr = unsafe {
        qjs::JS_GetArrayBuffer(ctx.as_raw().as_ptr(), &mut buf_size, resolved.buf.as_raw())
    };
    if ptr.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(on_detached_or_oob(ctx));
    }
    let buf_size = buf_size as usize;
    if resolved.end > buf_size || (resolved.buf_size != usize::MAX && resolved.buf_size != buf_size)
    {
        return Err(on_detached_or_oob(ctx));
    }
    Ok((ptr, buf_size))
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
    let view = resolve_uint8_array_buffer(ctx, value, "Expected Uint8Array", &|ctx| {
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

/// Validates and roots a Uint8Array view WITHOUT extracting its raw
/// backing-store pointer: brand check, `JS_GetTypedArrayBuffer`
/// (detached/out-of-bounds validation in pure C), backing-buffer
/// root, shared check, and resizable classification plus current
/// buffer-size validation via the bootstrap-captured pristine
/// getters. The frozen range in the result is later re-validated by
/// [`fetch_uint8_buffer_ptr`].
fn resolve_uint8_array_buffer_no_ptr<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    on_detached_or_oob: &impl Fn(&Ctx<'js>) -> rquickjs::Error,
) -> Result<ResolvedUint8BufferNoPtr<'js>> {
    let Ok(ta) = TypedArray::<u8>::from_value(value.clone()) else {
        return Err(Exception::throw_type(ctx, type_msg));
    };
    let raw_ctx = ctx.as_raw().as_ptr();
    // PURE C API ONLY: `JS_GetTypedArrayBuffer` returns the backing
    // buffer, the byte offset AND the live byte length through
    // out-params, and throws (in C, with zero JS execution) when the
    // view is detached or out of bounds. No JS property lookup of
    // any kind happens here, so no caller-installed getter on
    // `ArrayBuffer.prototype` / `TypedArray.prototype` can run.
    let mut byte_offset: qjs::size_t = 0;
    let mut byte_length: qjs::size_t = 0;
    let buf_raw = unsafe {
        qjs::JS_GetTypedArrayBuffer(
            raw_ctx,
            ta.as_value().as_raw(),
            &mut byte_offset,
            &mut byte_length,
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

    // Shared check via the pure C `JS_GetClassID` query.
    let is_shared = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .shared_array_buffer_class_id
            .is_some_and(|sab_id| unsafe { qjs::JS_GetClassID(buf.as_raw()) } == sab_id)
    };

    // Resizable check BEFORE the raw backing pointer is captured.
    // QuickJS exports no `JS_IsResizableArrayBuffer` /
    // `JS_GetArrayBufferMaxByteLength` C function, so this uses the
    // bootstrap-captured pristine intrinsic getters (C functions
    // reading the internal `max_byte_length` slot, captured before
    // user code could replace the prototype accessors). Calling
    // them cannot run caller-installed getters, cannot be spoofed,
    // and cannot detach/resize the buffer. The max-vs-current
    // comparison uses the BUFFER's current length (pristine
    // `byteLength` getter), never the view length: a zero-length
    // view over a normal buffer must not be flagged resizable.
    // The classification is frozen in `ResolvedUint8Buffer` and
    // shared by `with_uint8_array_bytes_non_shared` and
    // `wipe_uint8_array_secret` alike.
    // The current buffer length comes from the same pristine
    // `byteLength` getter (never `JS_GetArrayBuffer`), so the range
    // can be validated in this no-pointer phase; shared buffers skip
    // the getters and are size-revalidated at pointer-fetch time.
    let (is_resizable, buf_size) = if is_shared {
        (false, usize::MAX)
    } else {
        // 0 = resizable, 1 = maxByteLength, 2 = byteLength (buffer).
        let pristine_getter = |which: u8| -> std::result::Result<Function<'js>, rquickjs::Error> {
            let state = ctx
                .userdata::<super::vael::VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            let persistent = match which {
                0 => state.array_buffer_resizable.as_ref(),
                1 => state.array_buffer_max_byte_length.as_ref(),
                _ => state.array_buffer_byte_length.as_ref(),
            }
            .ok_or(rquickjs::Error::Unknown)?;
            persistent.clone().restore(ctx)
        };
        let pristine_number = |which: u8| -> std::result::Result<Option<f64>, rquickjs::Error> {
            let getter = pristine_getter(which)?;
            let val: Value<'js> = match getter.call((rquickjs::function::This(buf.clone()),)) {
                Ok(v) => v,
                Err(_) => {
                    if ctx.has_exception() {
                        let _ = ctx.catch();
                    }
                    return Err(on_detached_or_oob(ctx));
                }
            };
            Ok(val.as_number())
        };
        let getter = pristine_getter(0)?;
        let flag_val: Value<'js> = match getter.call((rquickjs::function::This(buf.clone()),)) {
            Ok(v) => v,
            Err(_) => {
                if ctx.has_exception() {
                    let _ = ctx.catch();
                }
                return Err(on_detached_or_oob(ctx));
            }
        };
        let buffer_len = pristine_number(2)?;
        let is_resizable = if flag_val.as_bool() == Some(true) {
            true
        } else {
            let max = pristine_number(1)?;
            max.is_some_and(|max| buffer_len.is_some_and(|len| max > len))
        };
        let buf_size = buffer_len
            .and_then(|len| if len >= 0.0 { Some(len as usize) } else { None })
            .unwrap_or(usize::MAX);
        (is_resizable, buf_size)
    };

    let offset = byte_offset as usize;
    let end = offset
        .checked_add(byte_length as usize)
        .ok_or_else(|| on_detached_or_oob(ctx))?;
    if end > buf_size {
        return Err(on_detached_or_oob(ctx));
    }
    Ok(ResolvedUint8BufferNoPtr {
        buf,
        buf_size,
        offset,
        end,
        is_shared,
        is_resizable,
    })
}

fn resolve_uint8_array_buffer<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    on_detached_or_oob: &impl Fn(&Ctx<'js>) -> rquickjs::Error,
) -> Result<ResolvedUint8Buffer<'js>> {
    let resolved = resolve_uint8_array_buffer_no_ptr(ctx, value, type_msg, on_detached_or_oob)?;
    // Capture the raw pointer LAST: from here until the caller has
    // finished reading/wiping the slice, no JS executes at all.
    let (ptr, buf_size) = fetch_uint8_buffer_ptr(ctx, &resolved, on_detached_or_oob)?;
    Ok(ResolvedUint8Buffer {
        _buf: resolved.buf,
        ptr,
        buf_size,
        offset: resolved.offset,
        end: resolved.end,
        is_shared: resolved.is_shared,
        is_resizable: resolved.is_resizable,
    })
}

/// Validates a `Uint8Array` view (including resizable-`ArrayBuffer` views),
/// reports detached/OOB views via `on_detached_or_oob`, and passes its live
/// byte slice and `is_shared` flag (`SharedArrayBuffer`-backed) to `f` without
/// executing JavaScript while the slice is alive.
#[cfg(any(
    feature = "node-compat",
    feature = "vael-archive",
    feature = "vael-crypto",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fs",
    feature = "vael-ssh",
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
    let resolved = resolve_uint8_array_buffer(ctx, value, type_msg, &on_detached_or_oob)?;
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
    let resolved = resolve_uint8_array_buffer(ctx, value, type_msg, &|ctx| {
        Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds")
    })?;
    if resolved.is_shared {
        return Err(Exception::throw_type(
            ctx,
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    // Immutable backing stores are rejected before any byte is written:
    // JS is forbidden to mutate them, so writing through the raw pointer
    // would silently corrupt an immutable buffer (SEC-R2-1). This single
    // check covers every mutable-view consumer (sync and async reads).
    // SAFETY: `resolved._buf` is a live ArrayBuffer retained by the
    // resolved view for the duration of this call.
    if unsafe { qjs::JS_IsImmutableArrayBuffer(resolved._buf.as_raw()) } == 1 {
        return Err(Exception::throw_type(
            ctx,
            "ArrayBufferView buffer is immutable",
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

/// Zeroes the exact byte range of a non-shared `Uint8Array` without reading
/// `.constructor` or `.buffer` and without calling `fill`.
#[cfg(feature = "vael-os-facades")]
pub(crate) fn wipe_uint8_array_secret<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<()> {
    use zeroize::Zeroize as _;
    let resolved =
        resolve_uint8_array_buffer(ctx, value, "wipeSecret requires a Uint8Array", &|ctx| {
            Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds")
        })?;
    if resolved.is_shared {
        return Err(Exception::throw_type(
            ctx,
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if resolved.is_resizable {
        return Err(Exception::throw_type(
            ctx,
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    // SAFETY: the resolved view keeps its non-shared backing buffer alive, the
    // range is in bounds, and no JavaScript executes while the slice is alive.
    let slice = unsafe {
        &mut std::slice::from_raw_parts_mut(resolved.ptr, resolved.buf_size)
            [resolved.offset..resolved.end]
    };
    slice.zeroize();
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

/// Validates that `value` (when `Some` and not `undefined`) is a plain object
/// with no proxies, symbols, non-enumerable properties, or accessors, and
/// passes each own enumerable string property to `on_field`.
// `allow(dead_code)` unless a live direct consumer feature is present:
// the darwin/darwin-plist/linux/freebsd/os-facades/win32 bindings call
// the `parse_options_with_keys` / `parse_options_with_key_limit`
// variants (the plain variant is reached there only through
// `allow(dead_code)` wrapper helpers), so those features must NOT
// suppress the allowance — in a solo build of any of them this fn is
// dead and needs it. A single `cfg_attr` allowance also avoids the
// duplicate-attribute error a second unconditional `#[allow]` caused.
#[cfg_attr(
    not(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-html",
        feature = "vael-ssh",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(feature = "vael-os", feature = "vael-unix")
        )
    )),
    // Also covers `vael-darwin-plist`-only builds (plist uses the
    // key-limit variant, leaving `parse_options` unused).
    allow(dead_code)
)]
pub(super) fn parse_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    parse_options_inner(
        ctx,
        value,
        type_msg,
        || 2 * 1024 * 1024,
        None,
        256,
        None,
        on_field,
    )
}

/// Like [`parse_options`], but each key's UTF-16 length
/// (`js_string_utf16_len`, no copy) is checked against the LIVE
/// remaining budget from `remaining_key_bytes`, evaluated on EVERY
/// iteration — callers close over their cumulative budget cell, so
/// a key copied after earlier keys consumed the budget is checked
/// against what is actually left, never a snapshot taken at object
/// entry. The check runs BEFORE the key is converted to a Rust
/// `String`. Over-budget keys fail with `limit_code` without
/// allocating.
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(super) fn parse_options_with_key_limit<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    remaining_key_bytes: impl FnMut() -> usize,
    limit_code: &'static str,
    on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    parse_options_inner(
        ctx,
        value,
        type_msg,
        remaining_key_bytes,
        Some(limit_code),
        // Mirrors `MAX_PLIST_OBJECTS` in vaeljs-std (65,536).
        65_536,
        None,
        on_field,
    )
}

/// Like [`parse_options`], but keys outside `allowed_keys` are
/// rejected EVEN IF their value is `undefined` (field closures
/// traditionally skip undefined values for known keys).
#[cfg_attr(
    not(any(
        feature = "vael-darwin",
        feature = "vael-freebsd",
        feature = "vael-linux",
        feature = "vael-os-facades",
        feature = "vael-win32",
        feature = "vael-win32-pe"
    )),
    allow(dead_code)
)]
pub(super) fn parse_options_with_keys<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    allowed_keys: &[&str],
    on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    parse_options_inner(
        ctx,
        value,
        type_msg,
        || 2 * 1024 * 1024,
        None,
        256,
        Some(allowed_keys),
        on_field,
    )
}

#[allow(clippy::too_many_arguments)]
fn parse_options_inner<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    mut remaining_key_bytes: impl FnMut() -> usize,
    limit_code: Option<&'static str>,
    max_properties: usize,
    allowed_keys: Option<&[&str]>,
    mut on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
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
        // Preserve any pending QuickJS exception exactly (Batch 3B):
        // never clear it and mask it behind a generic TypeError.
        if ctx.has_exception() {
            return Err(rquickjs::Error::Exception);
        }
        return Err(Exception::throw_type(ctx, type_msg));
    }

    // Own-property COUNT cap, checked from the enumerated length
    // BEFORE any key is scanned/converted.
    let limit_error = |ctx: &Ctx<'js>, msg: &'static str| -> rquickjs::Error {
        match limit_code {
            Some(code) => throw_coded_error(ctx, None, code, msg),
            None => Exception::throw_range(ctx, msg),
        }
    };
    if len as usize > max_properties {
        return Err(limit_error(ctx, "options exceed maximum property count"));
    }
    let key_budget_at_entry = remaining_key_bytes();
    let mut cumulative_key_bytes: usize = 0;

    for i in 0..len {
        let atom = unsafe { (*tab.add(i as usize)).atom };
        let raw_atom = unsafe { qjs::JS_AtomToValue(raw, atom) };
        // A failed atom conversion leaves a pending QuickJS exception:
        // surface it immediately instead of letting the descriptor
        // lookup or conversion mask it behind a later generic error
        // (Batch 3B, as in `parse_options_raw_keys`).
        if unsafe { qjs::JS_IsException(raw_atom) } {
            return Err(rquickjs::Error::Exception);
        }
        // Wrap the owned atom value BEFORE the `has_exception` check so
        // an early return frees it via Drop — never leak `raw_atom`.
        let atom_val = unsafe { Value::from_raw(ctx.clone(), raw_atom) };
        if ctx.has_exception() {
            return Err(rquickjs::Error::Exception);
        }
        if atom_val.is_symbol() {
            return Err(Exception::throw_type(
                ctx,
                "options must not contain symbol properties",
            ));
        }

        let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
        let found = unsafe { qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), value.as_raw(), atom) };
        if found <= 0 {
            // Preserve any pending QuickJS exception exactly (Batch
            // 3B) instead of clearing it behind a generic TypeError.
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
        // Pre-check the key's length BEFORE converting it to a Rust
        // string: `js_string_utf16_len` reads the JS string's cached
        // length with no copy, and UTF-8 byte length is at least the
        // UTF-16 unit count, so exceeding the budget here proves the
        // converted key would exceed it too.
        // Batch 3B exception preservation: if a pending QuickJS
        // exception exists, propagate it exactly instead of masking
        // it behind a generic TypeError.
        let key_utf16_len = match js_string_utf16_len(ctx, &atom_val) {
            Some(len) => len,
            None => {
                if ctx.has_exception() {
                    return Err(rquickjs::Error::Exception);
                }
                return Err(Exception::throw_type(ctx, type_msg));
            }
        };
        cumulative_key_bytes = cumulative_key_bytes.saturating_add(key_utf16_len);
        if key_utf16_len > remaining_key_bytes() || cumulative_key_bytes > key_budget_at_entry {
            return Err(limit_error(ctx, "options key exceeds maximum length"));
        }
        let key = match JsString::from_value(atom_val).and_then(|s| s.to_string()) {
            Ok(key) => key,
            Err(_) => {
                // Preserve a pending QuickJS exception (e.g. a
                // throwing getter/toString): propagate the exact
                // error instead of masking it behind a generic
                // TypeError (Batch 3B).
                if ctx.has_exception() {
                    return Err(rquickjs::Error::Exception);
                }
                return Err(Exception::throw_type(ctx, type_msg));
            }
        };
        // EXACT UTF-8 byte budget check (matching V8): the UTF-16
        // pre-check is only a lower bound, so multibyte keys are
        // re-checked against the live budget with their true byte
        // length before the field handler runs.
        if key.len() > remaining_key_bytes() {
            return Err(limit_error(ctx, "options key exceeds maximum length"));
        }
        if let Some(allowed) = allowed_keys
            && !allowed.contains(&key.as_str())
        {
            return Err(Exception::throw_type(ctx, "unknown property in options"));
        }
        on_field(ctx, &key, &field_val)?;
    }
    Ok(())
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
// Only `fetch.rs` calls this live (header/query record parsing);
// `parse_options` itself now goes through `parse_options_inner`. A
// single allowance keyed on the sole consumer replaces the former
// pair of overlapping `cfg_attr`s, which collided as a duplicate
// attribute in every build without `vael-fetch` or a listed feature.
#[cfg_attr(not(feature = "vael-fetch"), allow(dead_code))]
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
        if unsafe { qjs::JS_IsException(raw_atom) } {
            return Err(rquickjs::Error::Exception);
        }
        // Wrap the owned atom value BEFORE the `has_exception` check so
        // an early return frees it via Drop — never leak `raw_atom`.
        let atom_val = unsafe { Value::from_raw(ctx.clone(), raw_atom) };
        if ctx.has_exception() {
            return Err(rquickjs::Error::Exception);
        }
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

/// Errors from [`js_string_to_zeroizing_utf8`] (secret extraction).
/// Separate from [`BoundedStringError`] so its exhaustive matches
/// elsewhere stay untouched.
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades",
    feature = "vael-win32",
    feature = "node-compat",
    feature = "vael-keepass",
    feature = "vael-db"
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum SecretStringError {
    NotString,
    TooLarge,
    Engine,
    /// A UTF-16 code unit sequence contained an unpaired surrogate.
    InvalidSurrogate,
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
        // Preserve the pending QuickJS exception (do NOT catch/clear
        // it) so callers observing `ctx.has_exception()` propagate it
        // exactly instead of masking it behind a generic error.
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
pub(crate) fn js_string_utf16_len<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Option<usize> {
    raw_js_string_utf16_len(ctx, value.as_raw())
}

/// Counts `object`'s total own properties (string AND symbol keys)
/// by enumerating their atoms and discarding them unread.
///
/// No atom is ever converted to a JS value or a Rust string
/// (`JS_AtomToValue` / `JS_ToCStringLen2` are never called), so —
/// unlike enumerating/converting property names — this avoids all
/// Rust heap allocations and JS string/atom copies, and keys of any
/// length or encoding (multibyte keys such as six `é` characters or
/// a huge 1 MiB key) cost no key-string conversion.
///
/// That is not allocation-free overall: QuickJS's
/// `JS_GetOwnPropertyNames` C API still allocates a temporary
/// `JSPropertyEnum` table inside QuickJS proportional to the
/// object's own-property count, until `vaeljs-quickjs-sys` exposes
/// a native property-count C API. The enumeration table is freed
/// immediately via [`PropertyEnumGuard`] (`JS_FreePropertyEnum`)
/// before returning. On failure (`JS_GetOwnPropertyNames < 0`) any
/// pending QuickJS exception is PRESERVED (never caught/cleared
/// here) and propagated as `Error::Exception`.
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(super) fn count_own_properties<'js>(ctx: &Ctx<'js>, object: &Object<'js>) -> Result<usize> {
    let raw = ctx.as_raw().as_ptr();
    let mut tab: *mut qjs::JSPropertyEnum = std::ptr::null_mut();
    let mut count: u32 = 0;
    let flags = (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_SYMBOL_MASK) as std::ffi::c_int;
    // SAFETY: `raw` is the live context for `ctx` and `object` is an
    // object in it. `JS_GetOwnPropertyNames` writes the enumeration
    // table and count through the out-pointers; the guard frees the
    // table (and its atoms) exactly once on every path, including
    // the error path below.
    let rc =
        unsafe { qjs::JS_GetOwnPropertyNames(raw, &mut tab, &mut count, object.as_raw(), flags) };
    let _guard = PropertyEnumGuard {
        raw,
        tab,
        len: count,
    };
    if rc < 0 {
        // Preserve any pending exception for the caller instead of
        // catching/clearing it and substituting a new error.
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(count as usize)
}

#[allow(dead_code)]
struct Utf16CStringGuard {
    raw_ctx: *mut qjs::JSContext,
    ptr: *const u16,
    /// UTF-16 code-unit length of the buffer at `ptr`.
    len: usize,
    /// Wipe `[ptr, ptr+len)` with volatile stores before freeing.
    /// Only ever `true` when the buffer is PROVEN to be a fresh
    /// temporary allocation (see `js_string_to_zeroizing_utf8`):
    /// verified against quickjs.c, `JS_ToCStringLenUTF16` returns
    /// `str16(p)` — for a wide-char NORMAL source it ALIASES the
    /// live immutable JS string (wiping would corrupt it), and only
    /// otherwise (8-bit Latin-1 or non-normal source) does it
    /// `js_malloc` a fresh temporary JSString via `js_alloc_string`
    /// and `copy_str16`, freed by `JS_FreeCStringUTF16` (which calls
    /// `JS_FreeValueRT`). It does NOT always allocate, so callers
    /// must prove freshness before setting this flag.
    wipe: bool,
}

impl Drop for Utf16CStringGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            if self.wipe {
                // Buffer is a fresh temporary (proven by the
                // double-call probe): scrub every code unit before
                // the heap block is released, so the secret plaintext
                // does not survive in freed memory.
                for offset in 0..self.len {
                    // SAFETY: `ptr` is a writable fresh allocation of
                    // at least `len` UTF-16 units, still owned here.
                    unsafe { self.ptr.add(offset).cast_mut().write_volatile(0) };
                }
                std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
            }
            // SAFETY: `ptr` came from `JS_ToCStringLenUTF16` in this
            // call and has not been freed yet.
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
    let unit_len = usize::try_from(length).unwrap_or(usize::MAX);
    let _guard = Utf16CStringGuard {
        raw_ctx,
        ptr,
        len: unit_len,
        wipe: false,
    };
    if unit_len > max_bytes {
        return Err(BoundedStringError::TooLarge);
    }
    // SAFETY: QuickJS returns `length` initialized UTF-16 code units valid
    // until `_guard` drops (`JS_FreeCStringUTF16`).
    let units = unsafe { std::slice::from_raw_parts(ptr, unit_len) };
    let cap = unit_len.saturating_mul(3).min(max_bytes);
    let mut out = String::new();
    // Fallible reservation (no infallible `with_capacity` abort): `cap`
    // bounds the final length, so pushes below never need to grow.
    out.try_reserve_exact(cap)
        .map_err(|_| BoundedStringError::Engine)?;
    for decoded in std::char::decode_utf16(units.iter().copied()) {
        let ch = decoded.unwrap_or('\u{FFFD}');
        if out.len().saturating_add(ch.len_utf8()) > max_bytes {
            return Err(BoundedStringError::TooLarge);
        }
        out.push(ch);
    }
    Ok(out)
}

/// Strict secret extractor: transcodes a JS string through its
/// UTF-16 code units (`JS_ToCStringLenUTF16`, guarded) directly
/// into a [`Zeroizing<String>`] — never through an unwiped
/// QuickJS UTF-8 `CString` intermediate. The UTF-16 length is
/// checked against `max_bytes` BEFORE copying, each decoded char
/// is length-checked incrementally as it is pushed, unpaired
/// surrogates are `InvalidSurrogate`, and the buffer is wiped on
/// drop on EVERY path (including both error returns), because the
/// `Zeroizing` wrapper owns it from the first push.
///
/// Compiled only in feature unions that enable the `zeroize`
/// dependency (the secret-bearing `vael-linux` / `vael-darwin` /
/// `vael-os-facades` / `vael-win32` / `node-compat` builds).
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades",
    feature = "vael-win32",
    feature = "node-compat",
    feature = "vael-keepass",
    feature = "vael-db"
))]
#[allow(dead_code)]
pub(super) fn js_string_to_zeroizing_utf8<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    max_bytes: usize,
) -> std::result::Result<zeroize::Zeroizing<String>, SecretStringError> {
    if !value.is_string() {
        return Err(SecretStringError::NotString);
    }
    let Some(utf16_len) = js_string_utf16_len(ctx, value) else {
        return Err(SecretStringError::Engine);
    };
    if utf16_len > max_bytes {
        return Err(SecretStringError::TooLarge);
    }
    let mut length: qjs::size_t = 0;
    let raw_ctx = ctx.as_raw().as_ptr();
    let ptr = unsafe { qjs::JS_ToCStringLenUTF16(raw_ctx, &mut length, value.as_raw()) };
    if ptr.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(SecretStringError::Engine);
    }
    let unit_len = usize::try_from(length).unwrap_or(usize::MAX);
    // Prove whether the QuickJS buffer is a FRESH temporary or an
    // ALIAS of the live JS string, using only the public API
    // (verified against quickjs.c `JS_ToCStringLenUTF16`): for a
    // wide-char NORMAL source it returns `str16(p)` — the SAME live
    // storage on every call — while for any other source it
    // `js_malloc`s a NEW temporary JSString per call (`copy_str16`),
    // so two simultaneously-live results can never share an address.
    // Aliased  => never wipe (would corrupt the caller's string).
    // Fresh    => wipe BOTH temporaries before freeing them, so the
    //             secret plaintext does not survive in freed heap.
    // Each call bumps the string refcount (`js_force_tostring`
    // dups), and each result is freed exactly once below.
    let mut length2: qjs::size_t = 0;
    let ptr2 = unsafe { qjs::JS_ToCStringLenUTF16(raw_ctx, &mut length2, value.as_raw()) };
    if ptr2.is_null() {
        // `ptr2` failing PROVES `ptr` is a fresh temporary, not an
        // alias: in quickjs.c `JS_ToCStringLenUTF16` (verified at
        // vaeljs-quickjs-sys-0.0.0-alpha.0/quickjs.c:5192-5196)
        // aliases live storage ONLY when
        // `p->is_wide_char && p->kind == JS_STRING_KIND_NORMAL`;
        // every other source goes through
        // `q = js_alloc_string(ctx, p->len, true)` with
        // `if (!q) goto fail;` — the ONLY allocation-failure path.
        // A wide-normal (aliased) string therefore can never make
        // this call return NULL, so NULL here means the wide-normal
        // branch was NOT taken and `ptr` was `js_malloc`'d fresh by
        // the first call. Wiping it before freeing is safe (and
        // keeps the secret plaintext out of the freed heap).
        for offset in 0..unit_len {
            // SAFETY: `ptr` is a fresh writable temporary of
            // `unit_len` UTF-16 units, still owned by this call.
            unsafe { ptr.add(offset).cast_mut().write_volatile(0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        // SAFETY: `ptr` is live and owned by this call.
        unsafe { qjs::JS_FreeCStringUTF16(raw_ctx, ptr) };
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(SecretStringError::Engine);
    }
    let fresh_temp = ptr != ptr2;
    if fresh_temp {
        let wipe_len = usize::try_from(length2).unwrap_or(0);
        for offset in 0..wipe_len {
            // SAFETY: `ptr2` is a fresh writable temporary of
            // `wipe_len` UTF-16 units, still owned by this call.
            unsafe { ptr2.add(offset).cast_mut().write_volatile(0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
    // SAFETY: `ptr2` is balanced by its own `JS_FreeCStringUTF16`.
    unsafe { qjs::JS_FreeCStringUTF16(raw_ctx, ptr2) };
    let _guard = Utf16CStringGuard {
        raw_ctx,
        ptr,
        len: unit_len,
        wipe: fresh_temp,
    };
    if unit_len > max_bytes {
        return Err(SecretStringError::TooLarge);
    }
    // SAFETY: QuickJS returns `length` initialized UTF-16 code units valid
    // until `_guard` drops (`JS_FreeCStringUTF16`).
    let units = unsafe { std::slice::from_raw_parts(ptr, unit_len) };
    // Copy into our OWN Zeroizing scratch and decode from there: the
    // scratch is wiped on drop on every path. The QuickJS buffer is
    // additionally wiped in the guard's drop when it is a proven
    // fresh temporary (never when it aliases the live string).
    let mut scratch_vec: Vec<u16> = Vec::new();
    scratch_vec
        .try_reserve_exact(unit_len)
        .map_err(|_| SecretStringError::Engine)?;
    scratch_vec.extend_from_slice(units);
    let scratch = zeroize::Zeroizing::new(scratch_vec);
    let cap = unit_len.saturating_mul(3).min(max_bytes);
    let mut out_string = String::new();
    out_string
        .try_reserve_exact(cap)
        .map_err(|_| SecretStringError::Engine)?;
    let mut out = zeroize::Zeroizing::new(out_string);
    for decoded in std::char::decode_utf16(scratch.iter().copied()) {
        let ch = decoded.map_err(|_| SecretStringError::InvalidSurrogate)?;
        if out.len().saturating_add(ch.len_utf8()) > max_bytes {
            return Err(SecretStringError::TooLarge);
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
    let unit_len = usize::try_from(length).unwrap_or(0);
    let _guard = Utf16CStringGuard {
        raw_ctx,
        ptr,
        len: unit_len,
        wipe: false,
    };
    // SAFETY: QuickJS returns `length` initialized UTF-16 code units valid
    // until `_guard` drops (`JS_FreeCStringUTF16`).
    let units = unsafe { std::slice::from_raw_parts(ptr, unit_len) };
    let cutoff = max_bytes.saturating_sub(suffix.len());
    let mut out = String::new();
    out.try_reserve_exact(unit_len.saturating_mul(3).min(max_bytes))
        .ok()?;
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
