//! Native `vael:config` / `vael:config/keepass` bindings for QuickJS.
//!
//! The shared JS facade (in `vaeljs-std`) resolves custom JS providers and
//! passes one JSON descriptor string to the native load host function; all
//! loading lives in [`vaeljs_std::config`] (zero Tokio).

use rquickjs::{Array, Ctx, Function, Object, Result, Value, function::Rest, module::ModuleDef};

use crate::native::{define_own_prop, freeze_native, new_null_proto_object};

/// Canonical specifier for `vael:config`.
pub(super) const SPECIFIER: &str = vaeljs_std::config::SPECIFIER;
/// Canonical specifier for `vael:config/keepass`.
pub(super) const KEEPASS_SPECIFIER: &str = vaeljs_std::config::KEEPASS_SPECIFIER;

fn host_load<'js>(_ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<String> {
    let Some(input) = args.0.first().and_then(|v| v.as_string()) else {
        return Ok("{\"ok\":false,\"code\":\"VAEL_CONFIG_INVALID_OPTION\",\"message\":\"config load input must be a string\"}".to_owned());
    };
    let text = input.to_string()?;
    Ok(vaeljs_std::config::load_envelope(&text))
}

fn host_providers<'js>(ctx: Ctx<'js>) -> Result<Array<'js>> {
    let arr = Array::new(ctx)?;
    for (i, p) in vaeljs_std::config::enabled_providers().iter().enumerate() {
        arr.set(i, *p)?;
    }
    Ok(arr)
}

fn eval_factory<'js>(ctx: &Ctx<'js>, source: &str) -> Result<Function<'js>> {
    let wrapped = format!("(\n{source}\n)");
    ctx.eval(wrapped.as_str())
}

/// Creates the frozen public registry object for `vael:config`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory = eval_factory(ctx, vaeljs_std::config::JS_FACADE)?;
    let host = new_null_proto_object(ctx)?;
    define_own_prop(
        ctx,
        &host,
        "loadNative",
        Function::new(ctx.clone(), host_load)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "enabledProviders",
        Function::new(ctx.clone(), host_providers)?.call::<_, Value<'js>>(())?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "jsonParse",
        super::vael::captured_json_parse(ctx)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "jsonStringify",
        super::vael::captured_json_stringify(ctx)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectFreeze",
        super::vael::captured_object_freeze(ctx)?,
    )?;
    let globals = ctx.globals();
    if let Ok(weak_map) = globals.get::<_, Value<'js>>("WeakMap") {
        define_own_prop(ctx, &host, "WeakMap", weak_map)?;
    }
    if let Ok(promise) = globals.get::<_, Value<'js>>("Promise") {
        define_own_prop(ctx, &host, "Promise", promise)?;
    }
    if let Ok(obj) = globals.get::<_, Value<'js>>("Object")
        && let Some(obj_val) = obj.into_object()
    {
        if let Ok(create) = obj_val.get::<_, Value<'js>>("create") {
            define_own_prop(ctx, &host, "objectCreate", create)?;
        }
        if let Ok(dp) = obj_val.get::<_, Value<'js>>("defineProperty") {
            define_own_prop(ctx, &host, "objectDefineProperty", dp)?;
        }
    }
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

/// Creates the frozen public registry object for `vael:config/keepass`.
pub(super) fn keepass_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory = eval_factory(ctx, vaeljs_std::config::JS_KEEPASS_FACADE)?;
    let host = new_null_proto_object(ctx)?;
    define_own_prop(
        ctx,
        &host,
        "objectFreeze",
        super::vael::captured_object_freeze(ctx)?,
    )?;
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

/// Native QuickJS module served for `vael:config`.
pub(super) struct ConfigModule;

impl ModuleDef for ConfigModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(ctx, exports, SPECIFIER, vaeljs_std::config::EXPORTS)
    }
}

/// Native QuickJS module served for `vael:config/keepass`.
pub(super) struct ConfigKeepassModule;

impl ModuleDef for ConfigKeepassModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::KEEPASS_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            KEEPASS_SPECIFIER,
            vaeljs_std::config::KEEPASS_EXPORTS,
        )
    }
}
