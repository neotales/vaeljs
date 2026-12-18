//! Engine-only filesystem intrinsics. Deliberately independent of vaeljs-std.
#![cfg_attr(
    not(any(feature = "vael-fs", feature = "virtual-fs")),
    allow(dead_code)
)]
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
        r#"(function(modules) {
        const hooks = Object.create(null), bag = Object.create(null);
        bag.bindAbort = (Signal, _Controller, add, remove) => {
            const noop = () => {};
            const apply = Reflect.apply;
            const abortedGet = Signal ? Object.getOwnPropertyDescriptor(Signal.prototype, "aborted")?.get : undefined;
            const reasonGet = Signal ? Object.getOwnPropertyDescriptor(Signal.prototype, "reason")?.get : undefined;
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
            // Pristine state probe: prototype getters captured HERE
            // (bootstrap) so a guest-shadowed `signal.aborted` /
            // `signal.reason` can never alter cancellation decisions
            // made through this hook (mirrors `fs_hooks.js`).
            hooks.signalState = value => {
                if (!abortedGet || !hooks.signalBrand(value)) return null;
                try {
                    return {
                        aborted: apply(abortedGet, value, []),
                        reason: reasonGet ? apply(reasonGet, value, []) : undefined,
                    };
                } catch { return null; }
            };
        };
        modules.__vaelWebGlobals = bag;
        return hooks;
    })"#,
    )?;
    let hooks: Object = bridge.call((modules.clone(),))?;
    let private_globals: Object = ctx.eval("Object.create(globalThis)")?;
    let factory: Function = factory.call((private_globals.clone(),))?;
    factory.call::<_, ()>((modules,))?;
    hooks.set("constructors", private_globals)?;
    Ok(hooks)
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
    // The fs facade source exists only with the builtins `fs` feature
    // (`vael-fs`/`virtual-fs`); a `vael-fetch`-only build compiles this
    // module for the private AbortSignal hooks and no fs caller invokes
    // `install_with_web` there, so the prepared host is returned as-is.
    #[cfg(any(feature = "vael-fs", feature = "virtual-fs"))]
    {
        let factory: Function = ctx.eval(vaeljs_builtins::fs::FACADE_JS)?;
        factory.call((host,))
    }
    #[cfg(not(any(feature = "vael-fs", feature = "virtual-fs")))]
    {
        Ok(host)
    }
}

fn encode<'js>(ctx: Ctx<'js>, value: rquickjs::String<'js>) -> Result<TypedArray<'js, u8>> {
    let text = value.to_string().map_err(|_| invalid_utf8(&ctx))?;
    TypedArray::new(ctx, text.into_bytes())
}

fn invalid_utf8(ctx: &Ctx<'_>) -> rquickjs::Error {
    crate::native::throw_coded_error(ctx, None, "VAEL_FS_INVALID_UTF8", "Invalid UTF-8")
}

fn decode<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<String> {
    // Pure-Rust marker inside the callback; `invalid_utf8` builds a JS
    // error, so it runs only after the `&[u8]` borrow has ended.
    enum DecodeError {
        InvalidUtf8,
    }
    let decoded =
        crate::native::with_uint8_array_bytes(&ctx, &value, "Expected Uint8Array", |data| {
            Ok(std::str::from_utf8(data)
                .map(str::to_owned)
                .map_err(|_| DecodeError::InvalidUtf8))
        })?;
    match decoded {
        Ok(text) => Ok(text),
        Err(DecodeError::InvalidUtf8) => Err(invalid_utf8(&ctx)),
    }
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
