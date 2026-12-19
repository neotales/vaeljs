//! Native `Vael.permissions` facade for the QuickJS runtime.
//!
//! The frozen permissions object is built in Rust and installed on the
//! `Vael` global before it is frozen. Descriptor validation is strict:
//! the value must be a non-proxy plain object, only own data properties
//! named `domain`, `verb`, or `target` are read (via
//! `JS_GetOwnProperty`, which never invokes getters or walks the prototype
//! chain), accessor descriptors and unknown fields are rejected with
//! `TypeError`, and results are new deeply frozen snapshots with null
//! prototypes. Guest runtimes start locked, so `on`/`once` refuse with
//! `VAEL_PERMISSIONS_LOCKED`.

use std::ffi::CStr;
use std::mem::MaybeUninit;
use std::sync::Arc;

use rquickjs::{Ctx, Function, Object, Promise, Result, Value, qjs};
use vaeljs_module_policy::permissions::{
    PermissionDomain, PermissionError, PermissionState, VAEL_PERMISSION_INVALID_CODE,
    VAEL_PERMISSION_LIMIT_CODE, VAEL_PERMISSIONS_LOCKED_CODE, VAEL_PERMISSIONS_SEALED_CODE, Verb,
};

struct Descriptor {
    domain: PermissionDomain,
    verb: Option<Verb>,
    verb_name: Option<String>,
    target: Option<String>,
}

fn type_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    crate::native::throw_coded_type_error(
        ctx,
        VAEL_PERMISSION_INVALID_CODE,
        "invalid permission descriptor",
    )
}

fn own_value<'js>(ctx: &Ctx<'js>, object: qjs::JSValue, name: &CStr) -> Result<Option<Value<'js>>> {
    let raw = ctx.as_raw().as_ptr();
    let atom = unsafe { qjs::JS_NewAtom(raw, name.as_ptr()) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(rquickjs::Error::Unknown);
    }
    let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
    let found = unsafe { qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), object, atom) };
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    if found < 0 {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(type_error(ctx));
    }
    if found == 0 {
        return Ok(None);
    }
    let desc = unsafe { desc.assume_init() };
    let value = unsafe { Value::from_raw(ctx.clone(), desc.value) };
    let _getter = unsafe { Value::from_raw(ctx.clone(), desc.getter) };
    let _setter = unsafe { Value::from_raw(ctx.clone(), desc.setter) };
    if (desc.flags as u32 & qjs::JS_PROP_GETSET) != 0 {
        return Err(type_error(ctx));
    }
    Ok(Some(value))
}

fn parse_descriptor<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Descriptor> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(type_error(ctx));
    }
    let Some(object) = value.as_object() else {
        return Err(type_error(ctx));
    };
    // Plain-object prototype check without touching guest accessors.
    let proto = crate::native::get_prototype(ctx, value.as_raw())?;
    if !proto.is_null() {
        let fresh = Object::new(ctx.clone())?;
        let plain_proto = crate::native::get_prototype(ctx, fresh.as_raw())?;
        if proto != plain_proto {
            return Err(type_error(ctx));
        }
    }
    let mut domain_text: Option<String> = None;
    let mut verb_text: Option<String> = None;
    let mut target_text: Option<String> = None;
    let keys: Vec<String> = object
        .own_keys::<String>(rquickjs::Filter::new().string().symbol())
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| type_error(ctx))?;
    for key in &keys {
        if !matches!(key.as_str(), "domain" | "verb" | "target") {
            return Err(type_error(ctx));
        }
        let c_name = std::ffi::CString::new(key.as_str()).map_err(|_| type_error(ctx))?;
        let Some(field) = own_value(ctx, object.as_raw(), &c_name)? else {
            return Err(type_error(ctx));
        };
        if field.is_undefined() && key != "domain" {
            continue;
        }
        let Some(text) = field.as_string() else {
            return Err(type_error(ctx));
        };
        let text = text.to_string().map_err(|_| type_error(ctx))?;
        match key.as_str() {
            "domain" => domain_text = Some(text),
            "verb" => verb_text = Some(text),
            _ => target_text = Some(text),
        }
    }
    let Some(domain_text) = domain_text else {
        return Err(type_error(ctx));
    };
    let domain = PermissionDomain::parse(&domain_text).map_err(|_| type_error(ctx))?;
    let verb = match &verb_text {
        Some(text) => Some(domain.parse_verb(text).map_err(|_| type_error(ctx))?),
        None => None,
    };
    Ok(Descriptor {
        domain,
        verb,
        verb_name: verb_text,
        target: target_text,
    })
}

fn engine_of(ctx: &Ctx<'_>) -> Arc<vaeljs_module_policy::permissions::PermissionEngine> {
    match ctx.userdata::<crate::vael::VaelState>() {
        Some(state) => Arc::clone(&state.permissions),
        None => Arc::new(vaeljs_module_policy::permissions::PermissionEngine::deny_all()),
    }
}

fn base_of(ctx: &Ctx<'_>) -> std::path::PathBuf {
    match ctx.userdata::<crate::vael::VaelState>() {
        Some(state) => state.permission_cwd.clone(),
        None => std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/")),
    }
}

fn permission_failure(ctx: &Ctx<'_>, error: &PermissionError) -> rquickjs::Error {
    match error {
        PermissionError::Sealed => crate::native::throw_coded_error(
            ctx,
            None,
            VAEL_PERMISSIONS_SEALED_CODE,
            error.message(),
        ),
        PermissionError::LimitExceeded => {
            crate::native::throw_coded_error(ctx, None, VAEL_PERMISSION_LIMIT_CODE, error.message())
        }
        _ => type_error(ctx),
    }
}

fn status_object<'js>(
    ctx: &Ctx<'js>,
    descriptor: &Descriptor,
    state: PermissionState,
    locked: bool,
    sealed: bool,
    revision: &str,
) -> Result<Value<'js>> {
    let descriptor_obj = Object::new(ctx.clone())?;
    descriptor_obj.set_prototype(None)?;
    descriptor_obj.set("domain", descriptor.domain.as_str())?;
    if let Some(verb_name) = &descriptor.verb_name {
        descriptor_obj.set("verb", verb_name.as_str())?;
    }
    if let Some(target) = &descriptor.target {
        descriptor_obj.set("target", target.as_str())?;
    }
    let status = Object::new(ctx.clone())?;
    status.set_prototype(None)?;
    status.set("descriptor", descriptor_obj.clone())?;
    status.set("state", state.as_str())?;
    status.set("locked", locked)?;
    status.set("sealed", sealed)?;
    status.set("revision", revision)?;
    crate::vael::freeze(ctx, &descriptor_obj)?;
    crate::vael::freeze(ctx, &status)?;
    let _ = VAEL_PERMISSION_INVALID_CODE;
    Ok(status.into_value())
}

fn query_inner<'js>(
    ctx: &Ctx<'js>,
    descriptor_value: &Value<'js>,
    revoke: bool,
) -> Result<Value<'js>> {
    let engine = engine_of(ctx);
    let base = base_of(ctx);
    let descriptor = parse_descriptor(ctx, descriptor_value)?;
    if revoke && engine.is_sealed() {
        return Err(crate::native::throw_coded_error(
            ctx,
            None,
            VAEL_PERMISSIONS_SEALED_CODE,
            "permission revocation is sealed",
        ));
    }
    let result = if revoke {
        engine.revoke_scope(
            descriptor.domain,
            descriptor.verb,
            descriptor.target.as_deref(),
            &base,
        )
    } else {
        engine.query(
            descriptor.domain,
            descriptor.verb,
            descriptor.target.as_deref(),
            &base,
        )
    };
    match result {
        Ok(state) => status_object(
            ctx,
            &descriptor,
            state,
            engine.is_locked(),
            engine.is_sealed(),
            &engine.revision_string(),
        ),
        Err(error) => Err(permission_failure(ctx, &error)),
    }
}

fn query_sync<'js>(ctx: Ctx<'js>, descriptor: Value<'js>) -> Result<Value<'js>> {
    query_inner(&ctx, &descriptor, false)
}

fn revoke_sync<'js>(ctx: Ctx<'js>, descriptor: Value<'js>) -> Result<Value<'js>> {
    query_inner(&ctx, &descriptor, true)
}

fn async_call<'js>(ctx: &Ctx<'js>, descriptor: Value<'js>, revoke: bool) -> Result<Value<'js>> {
    match query_inner(ctx, &descriptor, revoke) {
        Ok(value) => {
            let (promise, resolve, _reject) = Promise::new(ctx)?;
            let _: Value<'js> = resolve.call((value,))?;
            Ok(promise.into_value())
        }
        Err(error) => {
            if ctx.has_exception() {
                let caught = ctx.catch();
                let (promise, _resolve, reject) = Promise::new(ctx)?;
                let _: Value<'js> = reject.call((caught,))?;
                Ok(promise.into_value())
            } else {
                Err(error)
            }
        }
    }
}

fn query_async<'js>(ctx: Ctx<'js>, descriptor: Value<'js>) -> Result<Value<'js>> {
    async_call(&ctx, descriptor, false)
}

fn revoke_async<'js>(ctx: Ctx<'js>, descriptor: Value<'js>) -> Result<Value<'js>> {
    // `query_inner` with revoke=true applies the revocation synchronously
    // before the resolved promise below is returned.
    async_call(&ctx, descriptor, true)
}

fn locked_throw<'js>(ctx: Ctx<'js>) -> Result<Value<'js>> {
    Err(crate::native::throw_coded_error(
        &ctx,
        None,
        VAEL_PERMISSIONS_LOCKED_CODE,
        "permission listeners are locked",
    ))
}

fn lock_fn(ctx: Ctx<'_>) -> Result<()> {
    engine_of(&ctx).lock();
    Ok(())
}

fn seal_fn(ctx: Ctx<'_>) -> Result<()> {
    engine_of(&ctx).seal();
    Ok(())
}

fn is_locked_fn(ctx: Ctx<'_>) -> bool {
    engine_of(&ctx).is_locked()
}

fn is_sealed_fn(ctx: Ctx<'_>) -> bool {
    engine_of(&ctx).is_sealed()
}

/// Builds the frozen `Vael.permissions` object for installation.
pub(super) fn install<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let permissions = Object::new(ctx.clone())?;
    permissions.set_prototype(None)?;
    permissions.set("query", Function::new(ctx.clone(), query_async)?)?;
    let query_sync_fn = Function::new(ctx.clone(), query_sync)?;
    permissions.set("querySync", query_sync_fn.clone())?;
    permissions.set("status", query_sync_fn)?;
    permissions.set("revoke", Function::new(ctx.clone(), revoke_async)?)?;
    permissions.set("revokeSync", Function::new(ctx.clone(), revoke_sync)?)?;
    permissions.set("on", Function::new(ctx.clone(), locked_throw)?)?;
    permissions.set("once", Function::new(ctx.clone(), locked_throw)?)?;
    permissions.set("lock", Function::new(ctx.clone(), lock_fn)?)?;
    permissions.set("seal", Function::new(ctx.clone(), seal_fn)?)?;
    permissions.set("isLocked", Function::new(ctx.clone(), is_locked_fn)?)?;
    permissions.set("isSealed", Function::new(ctx.clone(), is_sealed_fn)?)?;
    crate::vael::freeze(ctx, &permissions)?;
    Ok(permissions)
}
