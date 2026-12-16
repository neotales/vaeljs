//! V8/`deno_core` host ops for `vael:s3`.
//!
//! The shared JS facade ([`vaeljs_std::s3::JS_FACADE`]) validates options and
//! serializes a camelCase config/args pair; these ops parse the JSON and
//! dispatch to the engine-neutral [`vaeljs_std::s3`] core. Async variants run
//! on `spawn_blocking`; sync variants run inline. No Tokio types leak into
//! the core itself.
//!
//! Caller `AbortSignal`s arrive as `__cancelId`s in the args JSON: the
//! facade registers an abort listener that calls `op_vael_s3_cancel`
//! to cancel the real [`FetchCancelToken`] registered for that id, so
//! in-flight body reads/retry loops surface `VAEL_S3_ABORTED`.
//! `S3Client.fromEnv()` reads exclusively from the runtime's configured
//! env store (`WorkerEnvStore`), never the host process environment.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use deno_core::OpState;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use serde_json::Value as JsonValue;
use vaeljs_std::fetch::FetchCancelToken;
use vaeljs_std::s3::{
    S3Error, S3ErrorCode, S3GetStream, base64_encode, dispatch_s3_json_with_cancel,
    open_stream_from_json,
};

type CancelRegistry = Arc<Mutex<HashMap<String, FetchCancelToken>>>;
type StreamRegistry = Arc<Mutex<HashMap<u64, Arc<S3GetStream>>>>;

struct S3State {
    driver: Option<tokio::runtime::Handle>,
    cancels: CancelRegistry,
    streams: StreamRegistry,
    next_handle: Arc<AtomicU64>,
}

impl S3State {
    fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            streams: Arc::new(Mutex::new(HashMap::new())),
            next_handle: Arc::new(AtomicU64::new(1)),
        }
    }
}

fn parse_json_arg(text: &str, label: &str) -> Result<JsonValue, S3Error> {
    serde_json::from_str(text).map_err(|_| {
        S3Error::new(
            S3ErrorCode::InvalidOption,
            format!("{label} must be valid JSON"),
        )
    })
}

fn error_outcome(err: &S3Error) -> String {
    serde_json::json!({
        "ok": false,
        "code": err.code.as_str(),
        "message": err.message,
        "retryable": err.retryable,
    })
    .to_string()
}

/// Extracts `__cancelId` from args JSON (removing it so the core never
/// sees the internal field), get-or-create its token in the registry
/// (a pre-cancelled entry is honoured), and return the token.
fn take_cancel_token(
    args: &mut JsonValue,
    cancels: &CancelRegistry,
) -> Option<(String, FetchCancelToken)> {
    let id = args
        .as_object_mut()
        .and_then(|obj| obj.remove("__cancelId"))?
        .as_str()?
        .to_owned();
    let mut guard = cancels.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() > 128 {
        guard.clear();
    }
    let token = guard.entry(id.clone()).or_default().clone();
    Some((id, token))
}

fn drop_cancel_token(cancels: &CancelRegistry, id: &str) {
    if let Ok(mut guard) = cancels.lock() {
        guard.remove(id);
    }
}

fn run_dispatch_with_cancel(
    op: &str,
    config_json: &str,
    args_json: &str,
    cancel: Option<&FetchCancelToken>,
    cancels: &CancelRegistry,
) -> String {
    let config = match parse_json_arg(config_json, "s3 client config") {
        Ok(v) => v,
        Err(err) => return error_outcome(&err),
    };
    let mut args = match parse_json_arg(args_json, "s3 operation arguments") {
        Ok(v) => v,
        Err(err) => return error_outcome(&err),
    };
    let taken = take_cancel_token(&mut args, cancels);
    let (cancel_id, owned_token) = match taken {
        Some((id, token)) => (Some(id), Some(token)),
        None => (None, None),
    };
    let effective = cancel.or(owned_token.as_ref());
    let outcome = dispatch_s3_json_with_cancel(op, &config, &args, effective).to_string();
    if let Some(id) = cancel_id {
        drop_cancel_token(cancels, &id);
    }
    outcome
}

fn spawn_blocking_text<F>(
    state: &Rc<RefCell<OpState>>,
    work: F,
) -> Option<tokio::task::JoinHandle<Result<String, String>>>
where
    F: FnOnce() -> Result<String, String> + Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        Some(tokio::task::spawn_blocking(work))
    } else {
        let driver = state
            .borrow()
            .try_borrow::<S3State>()
            .and_then(|s| s.driver.clone());
        driver.map(|driver| driver.spawn_blocking(work))
    }
}

fn no_runtime_outcome() -> S3OutcomeText {
    S3OutcomeText(
        serde_json::json!({
            "ok": false,
            "code": "VAEL_S3_NETWORK",
            "message": "async s3 requires a Tokio runtime",
            "retryable": false,
        })
        .to_string(),
    )
}

struct S3OutcomeText(String);

impl<'a> ToV8<'a> for S3OutcomeText {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let text = v8::String::new(scope, &self.0)
            .ok_or_else(|| JsErrorBox::generic("s3 outcome string allocation failed"))?;
        Ok(text.into())
    }
}

#[op2]
#[string]
fn op_vael_s3_call(
    state: Rc<RefCell<OpState>>,
    #[string] op: String,
    #[string] config_json: String,
    #[string] args_json: String,
) -> String {
    let cancels = state.borrow().try_borrow::<S3State>().map_or_else(
        || Arc::new(Mutex::new(HashMap::new())),
        |s| Arc::clone(&s.cancels),
    );
    run_dispatch_with_cancel(&op, &config_json, &args_json, None, &cancels)
}

#[op2]
async fn op_vael_s3_call_async(
    state: Rc<RefCell<OpState>>,
    #[string] op: String,
    #[string] config_json: String,
    #[string] args_json: String,
) -> S3OutcomeText {
    let cancels = state.borrow().try_borrow::<S3State>().map_or_else(
        || Arc::new(Mutex::new(HashMap::new())),
        |s| Arc::clone(&s.cancels),
    );
    let work_cancels = Arc::clone(&cancels);
    let Some(join) = spawn_blocking_text(&state, move || {
        Ok(run_dispatch_with_cancel(
            &op,
            &config_json,
            &args_json,
            None,
            &work_cancels,
        ))
    }) else {
        return no_runtime_outcome();
    };
    match join.await {
        Ok(Ok(text)) => S3OutcomeText(text),
        Ok(Err(text)) => S3OutcomeText(text),
        Err(_) => S3OutcomeText(
            serde_json::json!({
                "ok": false,
                "code": "VAEL_S3_NETWORK",
                "message": "s3 worker task panicked or was cancelled",
                "retryable": true,
            })
            .to_string(),
        ),
    }
}

#[op2(fast)]
fn op_vael_s3_cancel(state: Rc<RefCell<OpState>>, #[string] id: String) {
    let cancels = state
        .borrow()
        .try_borrow::<S3State>()
        .map(|s| Arc::clone(&s.cancels));
    if let Some(cancels) = cancels {
        let mut guard = cancels.lock().unwrap_or_else(|e| e.into_inner());
        // Create-and-cancel so an abort racing ahead of the host call is
        // still honoured when the token is later picked up by id.
        guard.entry(id).or_default().cancel();
    }
}

#[op2]
async fn op_vael_s3_stream_open(
    state: Rc<RefCell<OpState>>,
    #[string] config_json: String,
    #[string] args_json: String,
) -> S3OutcomeText {
    let (cancels, streams, next_handle) = {
        let borrowed = state.borrow();
        match borrowed.try_borrow::<S3State>() {
            Some(s) => (
                Arc::clone(&s.cancels),
                Arc::clone(&s.streams),
                Arc::clone(&s.next_handle),
            ),
            None => (
                Arc::new(Mutex::new(HashMap::new())),
                Arc::new(Mutex::new(HashMap::new())),
                Arc::new(AtomicU64::new(1)),
            ),
        }
    };
    let Some(join) = spawn_blocking_text(&state, move || {
        let config =
            parse_json_arg(&config_json, "s3 client config").map_err(|e| error_outcome(&e))?;
        let mut args =
            parse_json_arg(&args_json, "s3 operation arguments").map_err(|e| error_outcome(&e))?;
        let taken = take_cancel_token(&mut args, &cancels);
        let (cancel_id, token) = match taken {
            Some((id, token)) => (Some(id), token),
            None => (None, FetchCancelToken::new()),
        };
        let stream = open_stream_from_json(&config, &args, token);
        match stream {
            Ok(stream) => {
                let handle = next_handle.fetch_add(1, Ordering::Relaxed);
                let etag = stream.etag.clone();
                let content_type = stream.content_type.clone();
                let version_id = stream.version_id.clone();
                streams
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(handle, Arc::new(stream));
                Ok(serde_json::json!({
                    "ok": true,
                    "value": {
                        "handle": handle,
                        "etag": etag,
                        "type": content_type,
                        "versionId": version_id,
                    },
                })
                .to_string())
            }
            Err(err) => {
                if let Some(id) = cancel_id {
                    drop_cancel_token(&cancels, &id);
                }
                Err(error_outcome(&err))
            }
        }
    }) else {
        return no_runtime_outcome();
    };
    match join.await {
        Ok(Ok(text)) => S3OutcomeText(text),
        Ok(Err(text)) => S3OutcomeText(text),
        Err(_) => S3OutcomeText(
            serde_json::json!({
                "ok": false,
                "code": "VAEL_S3_NETWORK",
                "message": "s3 stream worker panicked or was cancelled",
                "retryable": true,
            })
            .to_string(),
        ),
    }
}

#[op2]
async fn op_vael_s3_stream_read(
    state: Rc<RefCell<OpState>>,
    #[smi] handle: u32,
    #[smi] max_bytes: u32,
) -> S3OutcomeText {
    let stream = {
        let borrowed = state.borrow();
        borrowed.try_borrow::<S3State>().and_then(|s| {
            s.streams
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&(u64::from(handle)))
                .cloned()
        })
    };
    let Some(stream) = stream else {
        return S3OutcomeText(
            serde_json::json!({
                "ok": false,
                "code": "VAEL_S3_CLOSED",
                "message": "s3 stream handle is closed",
                "retryable": false,
            })
            .to_string(),
        );
    };
    let Some(join) = spawn_blocking_text(&state, move || {
        match stream.read_chunk(max_bytes.max(1) as usize) {
            Ok(bytes) => {
                let done = bytes.is_empty();
                Ok(serde_json::json!({
                    "ok": true,
                    "value": {
                        "done": done,
                        "dataBase64": base64_encode(&bytes),
                    },
                })
                .to_string())
            }
            Err(err) => Err(error_outcome(&err)),
        }
    }) else {
        return no_runtime_outcome();
    };
    match join.await {
        Ok(Ok(text)) => S3OutcomeText(text),
        Ok(Err(text)) => S3OutcomeText(text),
        Err(_) => S3OutcomeText(
            serde_json::json!({
                "ok": false,
                "code": "VAEL_S3_NETWORK",
                "message": "s3 stream read worker panicked or was cancelled",
                "retryable": true,
            })
            .to_string(),
        ),
    }
}

#[op2(fast)]
fn op_vael_s3_stream_close(state: Rc<RefCell<OpState>>, #[smi] handle: u32) {
    let stream = {
        let borrowed = state.borrow();
        borrowed.try_borrow::<S3State>().and_then(|s| {
            s.streams
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(u64::from(handle)))
        })
    };
    if let Some(stream) = stream {
        stream.close();
    }
}

#[op2]
#[string]
fn op_vael_s3_env_get(state: Rc<RefCell<OpState>>, #[string] name: String) -> Option<String> {
    // Exclusive: only the runtime's configured env store is consulted.
    // When no store is installed the configured environment is empty;
    // the host process environment is never read for vael:s3.
    #[cfg(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt"
    ))]
    {
        let borrowed = state.borrow();
        if let Some(store) = borrowed.try_borrow::<crate::runtime::WorkerEnvStore>() {
            return store.s3_get(&name);
        }
    }
    let _ = &name;
    None
}

#[op2(fast)]
fn op_vael_s3_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_proxy()
}

deno_core::extension!(
    vaeljs_s3,
    ops = [
        op_vael_s3_call,
        op_vael_s3_call_async,
        op_vael_s3_cancel,
        op_vael_s3_stream_open,
        op_vael_s3_stream_read,
        op_vael_s3_stream_close,
        op_vael_s3_env_get,
        op_vael_s3_is_proxy,
    ],
    state = |state| {
        state.put(S3State::capture());
    },
    docs = "S3 object storage ops behind `Vael.getBuiltInModule(\"vael:s3\")`."
);
