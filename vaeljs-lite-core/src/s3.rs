//! Native `vael:s3` bindings for QuickJS (non-`wasm32` only).
//!
//! The shared JS facade validates options and serializes a camelCase
//! config/args pair as JSON; these host functions dispatch to the
//! engine-neutral [`vaeljs_std::s3`] core. Async variants run on the
//! zero-Tokio `HostReactor` worker pool; sync variants run inline.
//! Caller `AbortSignal`s arrive as `__cancelId`s and are wired to real
//! [`FetchCancelToken`]s in the per-runtime registry. `fromEnv()` reads
//! exclusively from the runtime's configured env store.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rquickjs::{
    Ctx, Exception, Function, Object, Result, String as JsString, Value, function::Rest,
    module::ModuleDef,
};
use vaeljs_std::fetch::FetchCancelToken;
use vaeljs_std::s3::{
    S3Error, S3ErrorCode, S3GetStream, base64_encode, dispatch_s3_json_with_cancel,
    open_stream_from_json,
};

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

type CancelRegistry = Arc<Mutex<HashMap<String, FetchCancelToken>>>;
pub(super) struct StreamEntry {
    pub(super) stream: Arc<S3GetStream>,
    pub(super) cancel_id: Option<String>,
}
type StreamRegistry = Arc<Mutex<HashMap<u64, StreamEntry>>>;

/// Maximum simultaneously registered cancel tokens / live streams.
const MAX_ACTIVE_HANDLES: usize = 128;

fn fresh_cancels() -> CancelRegistry {
    Arc::new(Mutex::new(HashMap::new()))
}

fn bail_outcome(err: &S3Error) -> String {
    serde_json::json!({
        "ok": false,
        "code": err.code.as_str(),
        "message": err.message,
        "retryable": err.retryable,
    })
    .to_string()
}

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
        "cancelOp",
        Function::new(ctx.clone(), host_cancel_op)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "streamOpen",
        Function::new(ctx.clone(), host_stream_open)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "streamRead",
        Function::new(ctx.clone(), host_stream_read)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "streamClose",
        Function::new(ctx.clone(), host_stream_close)?,
        1,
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

fn cancels_of<'js>(ctx: &Ctx<'js>) -> CancelRegistry {
    ctx.userdata::<super::vael::VaelState>()
        .map_or_else(fresh_cancels, |state| Arc::clone(&state.s3_cancels))
}

fn streams_of<'js>(ctx: &Ctx<'js>) -> StreamRegistry {
    ctx.userdata::<super::vael::VaelState>().map_or_else(
        || Arc::new(Mutex::new(HashMap::new())),
        |state| Arc::clone(&state.s3_streams),
    )
}

fn next_handle_of<'js>(ctx: &Ctx<'js>) -> Arc<AtomicU64> {
    ctx.userdata::<super::vael::VaelState>().map_or_else(
        || Arc::new(AtomicU64::new(1)),
        |state| Arc::clone(&state.s3_next_handle),
    )
}

/// Get-or-create the token for `id` (honouring a pre-cancelled entry),
/// removing `__cancelId` from the args object.
fn take_cancel_token(
    args: &mut serde_json::Value,
    cancels: &CancelRegistry,
) -> std::result::Result<Option<(String, FetchCancelToken)>, S3Error> {
    let Some(id) = args
        .as_object_mut()
        .and_then(|obj| obj.remove("__cancelId"))
        .and_then(|v| v.as_str().map(ToOwned::to_owned))
    else {
        return Ok(None);
    };
    let mut guard = cancels.lock().unwrap_or_else(|e| e.into_inner());
    if !guard.contains_key(&id) && guard.len() >= MAX_ACTIVE_HANDLES {
        return Err(S3Error::new(
            S3ErrorCode::Limit,
            "too many active s3 cancellation registrations",
        ));
    }
    let token = guard.entry(id.clone()).or_default().clone();
    Ok(Some((id, token)))
}

/// Removes a stream entry, drops its paired cancel registration and
/// closes the stream (non-blocking). Runs on every terminal path.
fn remove_stream(streams: &StreamRegistry, cancels: &CancelRegistry, handle: u64) {
    let entry = streams
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&handle);
    if let Some(entry) = entry {
        if let Some(id) = &entry.cancel_id {
            drop_cancel_token(cancels, id);
        }
        entry.stream.close();
    }
}

fn drop_cancel_token(cancels: &CancelRegistry, id: &str) {
    if let Ok(mut guard) = cancels.lock() {
        guard.remove(id);
    }
}

fn parse_json(text: &str, label: &str) -> std::result::Result<serde_json::Value, S3Error> {
    serde_json::from_str(text).map_err(|_| {
        S3Error::new(
            S3ErrorCode::InvalidOption,
            format!("{label} must be valid JSON"),
        )
    })
}

fn run_dispatch_with_cancels(
    op: &str,
    config_json: &str,
    args_json: &str,
    cancels: &CancelRegistry,
) -> String {
    let outcome = (|| -> std::result::Result<serde_json::Value, S3Error> {
        let config = parse_json(config_json, "s3 client config")?;
        let mut args = parse_json(args_json, "s3 operation arguments")?;
        let taken = take_cancel_token(&mut args, cancels)?;
        let (cancel_id, token) = match taken {
            Some((id, token)) => (Some(id), Some(token)),
            None => (None, None),
        };
        let value = dispatch_s3_json_with_cancel(op, &config, &args, token.as_ref());
        if let Some(id) = cancel_id {
            drop_cancel_token(cancels, &id);
        }
        Ok(value)
    })();
    match outcome {
        Ok(value) => value.to_string(),
        Err(err) => bail_outcome(&err),
    }
}

/// Runs `job` (which returns the outcome JSON text) on the reactor
/// worker pool and resolves a JS promise with that text.
fn reactor_text_promise<'js>(
    ctx: &Ctx<'js>,
    job: Box<dyn FnOnce() -> String + Send + 'static>,
) -> Result<Value<'js>> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let cancel = Arc::new(AtomicBool::new(false));
    let mut reactor = state.reactor.borrow_mut();
    let outcomes = reactor.completions_handle();
    let (op_id, promise) = reactor.create_promise(
        ctx,
        false,
        Some(crate::reactor::CancelHandle::Flag(Arc::clone(&cancel))),
    )?;
    let worker_job = Box::new(move || {
        let text = job();
        outcomes.push_resolve(
            op_id,
            Box::new(move |ctx| {
                Ok(crate::reactor::JsOutcome::Resolve(
                    JsString::from_str(ctx.clone(), &text)?.into_value(),
                ))
            }),
        );
    });
    if let Err(err) = reactor.spawn_worker(worker_job) {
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
        let (promise, resolve, _) = rquickjs::Promise::new(ctx)?;
        let _ = resolve
            .call::<_, Value<'js>>((JsString::from_str(ctx.clone(), &text)?.into_value(),))?;
        return Ok(promise.into_value());
    }
    Ok(promise.into_value())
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
    let cancels = cancels_of(&ctx);
    let text = run_dispatch_with_cancels(&op, &config, &call_args, &cancels);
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
    let cancels = cancels_of(&ctx);
    reactor_text_promise(
        &ctx,
        Box::new(move || run_dispatch_with_cancels(&op, &config, &call_args, &cancels)),
    )
}

fn host_cancel_op<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "cancelOp takes exactly one argument",
        ));
    }
    let id = read_strict_string(&ctx, &args.0[0], "cancel id must be a string")?;
    let cancels = cancels_of(&ctx);
    let mut guard = cancels.lock().unwrap_or_else(|e| e.into_inner());
    // Create-and-cancel: an abort racing ahead of the host call is
    // honoured when the token is picked up by id in take_cancel_token.
    // At quota, drop the pre-registration instead of evicting others.
    if guard.contains_key(&id) || guard.len() < MAX_ACTIVE_HANDLES {
        guard.entry(id).or_default().cancel();
    }
    Ok(Value::new_undefined(ctx))
}

fn host_stream_open<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "streamOpen takes exactly two arguments",
        ));
    }
    let config = read_strict_string(&ctx, &args.0[0], "config must be a string")?;
    let call_args = read_strict_string(&ctx, &args.0[1], "args must be a string")?;
    let cancels = cancels_of(&ctx);
    let streams = streams_of(&ctx);
    let next_handle = next_handle_of(&ctx);
    reactor_text_promise(
        &ctx,
        Box::new(move || {
            let run = (|| -> std::result::Result<serde_json::Value, S3Error> {
                let config_v = parse_json(&config, "s3 client config")?;
                let mut args_v = parse_json(&call_args, "s3 operation arguments")?;
                if streams.lock().unwrap_or_else(|e| e.into_inner()).len() >= MAX_ACTIVE_HANDLES {
                    return Err(S3Error::new(
                        S3ErrorCode::Limit,
                        "too many active s3 streams",
                    ));
                }
                let taken = take_cancel_token(&mut args_v, &cancels)?;
                let (cancel_id, token) = match taken {
                    Some((id, token)) => (Some(id), token),
                    None => (None, FetchCancelToken::new()),
                };
                match open_stream_from_json(&config_v, &args_v, token) {
                    Ok(stream) => {
                        let handle = next_handle.fetch_add(1, Ordering::Relaxed);
                        let etag = stream.etag.clone();
                        let content_type = stream.content_type.clone();
                        let version_id = stream.version_id.clone();
                        streams.lock().unwrap_or_else(|e| e.into_inner()).insert(
                            handle,
                            StreamEntry {
                                stream: Arc::new(stream),
                                // Paired registration: kept while the
                                // stream lives, removed on every
                                // terminal path by remove_stream.
                                cancel_id,
                            },
                        );
                        Ok(serde_json::json!({
                            "ok": true,
                            "value": {
                                "handle": handle,
                                "etag": etag,
                                "type": content_type,
                                "versionId": version_id,
                            },
                        }))
                    }
                    Err(err) => {
                        if let Some(id) = cancel_id {
                            drop_cancel_token(&cancels, &id);
                        }
                        Err(err)
                    }
                }
            })();
            match run {
                Ok(value) => value.to_string(),
                Err(err) => bail_outcome(&err),
            }
        }),
    )
}

fn host_stream_read<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "streamRead takes exactly two arguments",
        ));
    }
    let handle = args.0[0]
        .as_number()
        .filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= 0.0)
        .map(|n| n as u64)
        .ok_or_else(|| Exception::throw_type(&ctx, "stream handle must be a number"))?;
    let max_bytes = args.0[1].as_number().map_or(262144, |n| n as usize);
    let streams = streams_of(&ctx);
    let cancels = cancels_of(&ctx);
    let stream = streams
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&handle)
        .map(|entry| Arc::clone(&entry.stream));
    let Some(stream) = stream else {
        let text = serde_json::json!({
            "ok": false,
            "code": "VAEL_S3_CLOSED",
            "message": "s3 stream handle is closed",
            "retryable": false,
        })
        .to_string();
        let (promise, resolve, _) = rquickjs::Promise::new(&ctx)?;
        let _ = resolve
            .call::<_, Value<'js>>((JsString::from_str(ctx.clone(), &text)?.into_value(),))?;
        return Ok(promise.into_value());
    };
    let work_streams = Arc::clone(&streams);
    reactor_text_promise(
        &ctx,
        Box::new(move || match stream.read_chunk(max_bytes.max(1)) {
            Ok(bytes) => {
                let done = bytes.is_empty();
                if done {
                    remove_stream(&work_streams, &cancels, handle);
                }
                serde_json::json!({
                    "ok": true,
                    "value": { "done": done, "dataBase64": base64_encode(&bytes) },
                })
                .to_string()
            }
            Err(err) => {
                remove_stream(&work_streams, &cancels, handle);
                bail_outcome(&err)
            }
        }),
    )
}

fn host_stream_close<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "streamClose takes exactly one argument",
        ));
    }
    let handle = args.0[0]
        .as_number()
        .filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= 0.0)
        .map(|n| n as u64)
        .ok_or_else(|| Exception::throw_type(&ctx, "stream handle must be a number"))?;
    let streams = streams_of(&ctx);
    let cancels = cancels_of(&ctx);
    // Non-blocking: cancelling the paired token wakes any blocked read
    // on its worker; never wait on the reader mutex here.
    remove_stream(&streams, &cancels, handle);
    Ok(Value::new_undefined(ctx))
}

fn host_env_get<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "envGet takes exactly one argument",
        ));
    }
    let name = read_strict_string(&ctx, &args.0[0], "env name must be a string")?;
    {
        let snap = crate::perm_state::snapshot(&ctx);
        if !snap.fast_path
            && crate::perm_state::check_env_snapshot(
                &snap,
                vaeljs_module_policy::permissions::EnvVerb::Read,
                &name,
                "vael:s3",
                "envGet",
            )
            .is_err()
        {
            return Ok(Value::new_undefined(ctx));
        }
    }
    // Exclusive: only the runtime's configured env store is consulted;
    // the host process environment is never read for vael:s3.
    #[allow(unused_mut)]
    let mut found: Option<String> = None;
    #[cfg(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt"
    ))]
    {
        if let Some(state) = ctx.userdata::<super::vael::VaelState>()
            && state.is_worker
        {
            found = state.env_store.borrow().s3_get(&name);
        }
    }
    let _ = &name;
    match found {
        Some(value) => Ok(JsString::from_str(ctx, &value)?.into_value()),
        None => Ok(Value::new_undefined(ctx)),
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
