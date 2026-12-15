//! Native `vael:s3` bindings for QuickJS.
//!
//! The shared JS facade validates options and serializes a camelCase
//! config/args pair as JSON; these host functions dispatch to the
//! engine-neutral [`vaeljs_std::s3`] core. Async variants run on the
//! zero-Tokio `HostReactor` worker pool; sync variants run inline.

use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};

use rquickjs::{
    Ctx, Exception, Function, Object, Result, String as JsString, Value, function::Rest,
    module::ModuleDef,
};
use vaeljs_std::s3::{S3Error, S3ErrorCode, dispatch_s3_json};

use crate::native::{define_own_method, freeze_native, new_null_proto_object};

/// Canonical module specifier for `vael:s3`.
pub(super) const SPECIFIER: &str = vaeljs_std::s3::MODULE_SPECIFIER;

/// Exact sorted named exports of `vael:s3`.
pub(super) const EXPORTS: &[&str] = &[
    "DEFAULT_MAX_KEYS",
    "DEFAULT_MAX_READ_BYTES",
    "DEFAULT_MULTIPART_THRESHOLD_BYTES",
    "DEFAULT_PART_SIZE_BYTES",
    "MAX_PART_COUNT",
    "S3Client",
    "S3Error",
    "S3File",
    "S3MultipartWriter",
];

/// Creates the frozen public registry object for `vael:s3`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory_source = format!("(\n{}\n)", vaeljs_std::s3::JS_FACADE);
    let factory: Function<'js> = ctx.eval(factory_source.as_str())?;
    let host = new_null_proto_object(ctx)?;
    define_own_method(
        ctx,
        &host,
        "callSync",
        Function::new(ctx.clone(), host_call_sync)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "callAsync",
        Function::new(ctx.clone(), host_call_async)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "envGet",
        Function::new(ctx.clone(), host_env_get)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "isProxy",
        Function::new(ctx.clone(), host_is_proxy)?,
        1,
    )?;
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

fn read_strict_string<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> Result<String> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let js_str =
        JsString::from_value(value.clone()).map_err(|_| Exception::throw_type(ctx, type_msg))?;
    js_str
        .to_string()
        .map_err(|_| Exception::throw_type(ctx, "string contains an unpaired UTF-16 surrogate"))
}

fn run_dispatch(op: &str, config_json: &str, args_json: &str) -> String {
    let parse = |text: &str, label: &str| -> std::result::Result<serde_json::Value, S3Error> {
        serde_json::from_str(text).map_err(|_| {
            S3Error::new(
                S3ErrorCode::InvalidOption,
                format!("{label} must be valid JSON"),
            )
        })
    };
    let outcome = (|| -> std::result::Result<serde_json::Value, S3Error> {
        let config = parse(config_json, "s3 client config")?;
        let args = parse(args_json, "s3 operation arguments")?;
        Ok(dispatch_s3_json(op, &config, &args))
    })();
    match outcome {
        Ok(value) => value.to_string(),
        Err(err) => serde_json::json!({
            "ok": false,
            "code": err.code.as_str(),
            "message": err.message,
            "retryable": false,
        })
        .to_string(),
    }
}

fn host_call_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 3 {
        return Err(Exception::throw_type(
            &ctx,
            "callSync takes exactly three arguments",
        ));
    }
    let op = read_strict_string(&ctx, &args.0[0], "op must be a string")?;
    let config = read_strict_string(&ctx, &args.0[1], "config must be a string")?;
    let call_args = read_strict_string(&ctx, &args.0[2], "args must be a string")?;
    let text = run_dispatch(&op, &config, &call_args);
    Ok(JsString::from_str(ctx, &text)?.into_value())
}

fn host_call_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 3 {
        return Err(Exception::throw_type(
            &ctx,
            "callAsync takes exactly three arguments",
        ));
    }
    let op = read_strict_string(&ctx, &args.0[0], "op must be a string")?;
    let config = read_strict_string(&ctx, &args.0[1], "config must be a string")?;
    let call_args = read_strict_string(&ctx, &args.0[2], "args must be a string")?;

    #[cfg(target_arch = "wasm32")]
    {
        let text = run_dispatch(&op, &config, &call_args);
        let (promise, resolve, _) = rquickjs::Promise::new(&ctx)?;
        let _ = resolve
            .call::<_, Value<'js>>((JsString::from_str(ctx.clone(), &text)?.into_value(),))?;
        return Ok(promise.into_value());
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let mut reactor = state.reactor.borrow_mut();
        let outcomes = reactor.completions_handle();
        let (op_id, promise) = reactor.create_promise(
            &ctx,
            false,
            Some(crate::reactor::CancelHandle::Flag(Arc::clone(&cancel))),
        )?;
        let job = Box::new(move || {
            if cancel_worker.load(Ordering::Acquire) {
                return;
            }
            let text = run_dispatch(&op, &config, &call_args);
            outcomes.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    Ok(crate::reactor::JsOutcome::Resolve(
                        JsString::from_str(ctx.clone(), &text)?.into_value(),
                    ))
                }),
            );
        });
        if let Err(err) = reactor.spawn_worker(job) {
            let _ = reactor.cancel_op(op_id);
            let msg = match err {
                crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
                crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
            };
            let text = serde_json::json!({
                "ok": false,
                "code": "VAEL_S3_NETWORK",
                "message": msg,
                "retryable": true,
            })
            .to_string();
            let (promise, resolve, _) = rquickjs::Promise::new(&ctx)?;
            let _ = resolve
                .call::<_, Value<'js>>((JsString::from_str(ctx.clone(), &text)?.into_value(),))?;
            return Ok(promise.into_value());
        }
        Ok(promise.into_value())
    }
}

fn host_env_get<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "envGet takes exactly one argument",
        ));
    }
    let name = read_strict_string(&ctx, &args.0[0], "env name must be a string")?;
    #[cfg(any(feature = "vael-env", feature = "node-compat"))]
    {
        let isolated: Option<String> = if let Some(state) = ctx.userdata::<super::vael::VaelState>()
        {
            state.env_store.borrow().get_vael(&name)
        } else {
            None
        };
        if let Some(value) = isolated {
            return Ok(JsString::from_str(ctx, &value)?.into_value());
        }
    }
    match std::env::var(&name) {
        Ok(value) => Ok(JsString::from_str(ctx, &value)?.into_value()),
        Err(_) => Ok(Value::new_undefined(ctx)),
    }
}

fn host_is_proxy<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "isProxy takes exactly one argument",
        ));
    }
    Ok(Value::new_bool(ctx, args.0[0].is_proxy()))
}

/// The native QuickJS module served for `vael:s3`.
pub(super) struct S3Module;

impl ModuleDef for S3Module {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SPECIFIER, EXPORTS, false)
    }
}
