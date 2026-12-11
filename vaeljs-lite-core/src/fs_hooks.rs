//! Engine-only filesystem intrinsics. Deliberately independent of vaeljs-std.
#![cfg_attr(not(feature = "vael-fs"), allow(dead_code))]
use rquickjs::{Ctx, Function, Object, Result, TypedArray, Value, qjs};

/// Reuse the local Web implementations without enabling Node, networking, or
/// a host reactor. The source fragments' small lexical environment is private.
#[cfg(feature = "virtual-fs")]
pub(super) fn install_virtual_web_globals<'js>(ctx: &Ctx<'js>) -> Result<()> {
    let streams: Object = ctx.eval(concat!(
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
        include_str!("../../vaeljs-node-core/src/js/stream_web.js"),
        "\nreturn streamWebMod; })()"
    ))?;
    let factory: Function = ctx.eval(concat!(
        "(",
        include_str!("../../vaeljs-node-core/src/js/web_globals.js"),
        ")"
    ))?;
    let modules = crate::native::new_null_proto_object(ctx)?;
    modules.set("node:stream/web", streams)?;
    let bridge: Function = ctx.eval(
        r#"(function(modules) {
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
    let hooks: Object = bridge.call((modules.clone(),))?;
    factory.call::<_, ()>((modules,))?;
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.fs_signal_hooks.borrow_mut() = Some(rquickjs::Persistent::save(ctx, hooks));
    Ok(())
}

/// Install while the realm is pristine, never on first user access.
pub(super) fn install<'js>(ctx: &Ctx<'js>, host: Object<'js>) -> Result<Object<'js>> {
    if let Some(state) = ctx.userdata::<crate::vael::VaelState>()
        && let Some(hooks) = state.fs_signal_hooks.borrow().as_ref()
    {
        let hooks = hooks.clone().restore(ctx)?;
        host.set("signalBrand", hooks.get::<_, Value>("signalBrand")?)?;
        host.set("signalSubscribe", hooks.get::<_, Value>("signalSubscribe")?)?;
    }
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
    let prepare: Function = ctx.eval(include_str!("fs_hooks.js"))?;
    let host: Object = prepare.call((host,))?;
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
