//! Engine-only filesystem intrinsics. Deliberately independent of vaeljs-std.
#![cfg_attr(not(feature = "vael-fs"), allow(dead_code))]
use rquickjs::{Ctx, Function, Object, Result, TypedArray, Value, qjs};

use vaeljs_builtins::web_intrinsics::{STREAM_WEB_JS, WEB_GLOBALS_JS};

/// Reuse Web implementations without installing their intrinsics as globals.
fn private_web<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let streams: Object = ctx.eval(format!(
        "{}{}\nreturn streamWebMod; }})()",
        r#"(function() {
        const fnCallBind = fn => Function.prototype.call.bind(fn);
        const makeTypeError = TypeError, makeRangeError = RangeError, makeError = Error;
        const makeWeakMap = WeakMap, makeSet = Set;
        const numberIsFinite = Number.isFinite;
        const weakMapGet = fnCallBind(WeakMap.prototype.get);
        const weakMapSet = fnCallBind(WeakMap.prototype.set);
        const objectCreate = Object.create, objectFreeze = Object.freeze;
        const getPrototypeOf = Object.getPrototypeOf;
        const ownOpt = (obj, key) => Object.hasOwn(obj, key) ? obj[key] : undefined;
        const defineDataProp = (obj, key, value) => Object.defineProperty(obj, key,
            {value, writable: true, configurable: true, enumerable: true});
        const makeNodeError = (Ctor, code, message) => {
            const error = new Ctor(message); defineDataProp(error, "code", code); return error;
        };
        "#,
        STREAM_WEB_JS,
    ))?;
    // The shared installer writes to its lexical globalThis. It can still
    // read the realm's built-in constructors without publishing Web globals.
    let factory: Function = ctx.eval(format!("(globalThis => ({WEB_GLOBALS_JS}))"))?;
    let modules = crate::native::new_null_proto_object(ctx)?;
    modules.set("node:stream/web", streams)?;
    let bridge: Function = ctx.eval(
        r#"(function(modules, parseUrl) {
        const parts = new WeakMap();
        const NativeTypeError = TypeError;
        const get = Function.prototype.call.bind(WeakMap.prototype.get);
        const set = Function.prototype.call.bind(WeakMap.prototype.set);
        class URL {
            constructor(input) { set(parts, this, parseUrl(input)); }
        }
        for (const name of ["protocol", "username", "password", "hostname", "port", "pathname", "search", "hash"]) {
            Object.defineProperty(URL.prototype, name, {get() {
                const fields = get(parts, this);
                if (!fields) throw new NativeTypeError("Expected URL");
                return fields[name];
            }});
        }
        modules["node:url"] = { URL };
        const hooks = Object.create(null), bag = Object.create(null);
        bag.bindAbort = (_Signal, _Controller, add, remove) => {
            const noop = () => {};
            hooks.signalBrand = value => {
                const valid = add(value, noop);
                if (valid) remove(value, noop);
                return valid;
            };
            hooks.signalSubscribe = (value, callback) => {
                add(value, callback);
                let active = true;
                return () => { if (active) { active = false; remove(value, callback); } };
            };
        };
        modules.__vaelWebGlobals = bag;
        return hooks;
    })"#,
    )?;
    let hooks: Object = bridge.call((modules.clone(), Function::new(ctx.clone(), url_parts)?))?;
    let private_globals: Object = ctx.eval("Object.create(globalThis)")?;
    let factory: Function = factory.call((private_globals.clone(),))?;
    factory.call::<_, ()>((modules,))?;
    hooks.set("constructors", private_globals)?;
    Ok(hooks)
}

fn url_parts<'js>(ctx: Ctx<'js>, input: String) -> Result<Object<'js>> {
    let url = url::Url::parse(&input)
        .map_err(|_| rquickjs::Exception::throw_type(&ctx, "Invalid URL"))?;
    let parts = crate::native::new_null_proto_object(&ctx)?;
    parts.set("protocol", format!("{}:", url.scheme()))?;
    parts.set("username", url.username())?;
    parts.set("password", url.password().unwrap_or_default())?;
    parts.set("hostname", url.host_str().unwrap_or_default())?;
    parts.set(
        "port",
        url.port().map_or_else(String::new, |n| n.to_string()),
    )?;
    parts.set("pathname", url.path())?;
    parts.set(
        "search",
        url.query()
            .filter(|s| !s.is_empty())
            .map_or_else(String::new, |s| format!("?{s}")),
    )?;
    parts.set(
        "hash",
        url.fragment()
            .filter(|s| !s.is_empty())
            .map_or_else(String::new, |s| format!("#{s}")),
    )?;
    Ok(parts)
}

/// Install while the realm is pristine, never on first user access.
pub(super) fn install<'js>(ctx: &Ctx<'js>, host: Object<'js>) -> Result<Object<'js>> {
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let virtual_fs = state.in_virtual_fs;
    let public_hooks = state.fs_signal_hooks.borrow().clone();
    drop(state);
    let (hooks, constructors) = if let Some(hooks) = public_hooks {
        (hooks.restore(ctx)?, ctx.globals())
    } else {
        let hooks = private_web(ctx)?;
        let constructors = hooks.get("constructors")?;
        (hooks, constructors)
    };
    install_with_web(ctx, host, hooks, constructors, virtual_fs)
}

fn install_with_web<'js>(
    ctx: &Ctx<'js>,
    host: Object<'js>,
    hooks: Object<'js>,
    constructors: Object<'js>,
    virtual_fs: bool,
) -> Result<Object<'js>> {
    host.set("signalBrand", hooks.get::<_, Value>("signalBrand")?)?;
    host.set("signalSubscribe", hooks.get::<_, Value>("signalSubscribe")?)?;
    let plain = Object::new(ctx.clone())?;
    // SAFETY: querying QuickJS's class ID on a live value is trap-free.
    let ordinary_class = unsafe { qjs::JS_GetClassID(plain.as_raw()) };
    host.set(
        "isOrdinaryObject",
        Function::new(ctx.clone(), move |value: Value<'js>| {
            // SAFETY: guarded by the object tag; no JS reflection or calls.
            value.is_object() && unsafe { qjs::JS_GetClassID(value.as_raw()) } == ordinary_class
        })?,
    )?;
    host.set(
        "isProxy",
        Function::new(ctx.clone(), |value: Value<'js>| {
            // SAFETY: total engine inspection; does not invoke proxy traps.
            unsafe { qjs::JS_IsProxy(value.as_raw()) }
        })?,
    )?;
    host.set("bytes", Function::new(ctx.clone(), bytes)?)?;
    host.set("encode", Function::new(ctx.clone(), encode)?)?;
    host.set("decode", Function::new(ctx.clone(), decode)?)?;
    let prepare: Function = ctx.eval(concat!("(", include_str!("fs_hooks.js"), "\n)"))?;
    let host: Object = prepare.call((host, constructors, virtual_fs))?;
    let factory: Function = ctx.eval(vaeljs_builtins::fs::FACADE_JS)?;
    factory.call((host,))
}

fn encode<'js>(ctx: Ctx<'js>, value: rquickjs::String<'js>) -> Result<TypedArray<'js, u8>> {
    let text = value.to_string().map_err(|_| invalid_utf8(&ctx))?;
    TypedArray::new(ctx, text.into_bytes())
}

fn invalid_utf8(ctx: &Ctx<'_>) -> rquickjs::Error {
    crate::native::throw_coded_error(ctx, None, "VAEL_FS_INVALID_UTF8", "Invalid UTF-8")
}

fn decode<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<String> {
    crate::native::with_uint8_array_bytes(&ctx, &value, "Expected Uint8Array", |data| {
        std::str::from_utf8(data)
            .map(str::to_owned)
            .map_err(|_| invalid_utf8(&ctx))
    })
}

fn bytes<'js>(ctx: Ctx<'js>, value: Value<'js>, copy: bool) -> Result<Value<'js>> {
    crate::native::fs_uint8_alias(&ctx, &value, copy)
}

#[cfg(all(test, feature = "virtual-fs"))]
pub(super) fn virtual_fs_abort_fixture<'js>(
    ctx: &Ctx<'js>,
) -> Result<(Object<'js>, Function<'js>)> {
    let hooks = private_web(ctx)?;
    let constructors: Object = hooks.get("constructors")?;
    let controller = constructors.get("AbortController")?;
    let host = crate::virtual_fs::host(ctx)?;
    let fs = install_with_web(ctx, host, hooks, constructors, true)?;
    Ok((fs, controller))
}
