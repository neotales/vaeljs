//! V8 boundary for the shared filesystem facade. No disk I/O runs in async
//! callbacks: submission snapshots inputs/acquires leases, join only materializes
//! owned results. Native weak handles and runtime shutdown own resource cleanup.
#![forbid(unsafe_code)]

use deno_core::{OpState, ToV8, op2, v8};
use deno_error::JsErrorBox;
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};
use vaeljs_std::fs::{FileHandleId, FsError};

#[path = "fs_dispatch.rs"]
mod dispatch;
use dispatch::{Backend, Output, Request};
#[path = "fs_intrinsics.rs"]
mod intrinsics;
pub(crate) use intrinsics::{CONFIGURE_JS, HOST_JS};

#[derive(Debug, thiserror::Error, deno_error::JsError)]
#[class(generic)]
#[property("code" = "VAEL_FS_TOO_LARGE")]
#[property("name" = "Error")]
#[error("Filesystem byte allocation failed")]
struct FsAllocationError;

struct Job {
    task: tokio::task::JoinHandle<Result<Output, FsError>>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    target: Option<ReadTarget>,
    permit: dispatch::Permit,
}

struct ReadTarget {
    view: v8::Global<v8::Uint8Array>,
    buffer: v8::Global<v8::ArrayBuffer>,
    offset: usize,
    length: usize,
}

struct FsState {
    backend: Arc<Backend>,
    driver: Option<tokio::runtime::Handle>,
    jobs: HashMap<u32, Job>,
    next_job: u32,
    weak: Vec<v8::Weak<v8::Object>>,
}

impl FsState {
    fn new() -> Self {
        Self {
            backend: Arc::new(Backend::new()),
            driver: tokio::runtime::Handle::try_current().ok(),
            jobs: HashMap::new(),
            next_job: 0,
            weak: Vec::new(),
        }
    }
    fn shutdown(&mut self) {
        for job in self.jobs.values() {
            job.cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        self.backend.shutdown();
    }
}
impl Drop for FsState {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) fn shutdown(js: &mut deno_core::JsRuntime) {
    if let Some(state) = js.op_state().borrow_mut().try_borrow_mut::<FsState>() {
        state.shutdown();
    }
}

#[cfg(test)]
pub(crate) fn resource_table(js: &deno_core::JsRuntime) -> Arc<vaeljs_std::fs::FileResourceTable> {
    Arc::clone(&js.op_state().borrow().borrow::<FsState>().backend.table)
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let key = v8::String::new(scope, key).unwrap();
    object.create_data_property(scope, key.into(), value);
}

fn bytes<'s>(scope: &mut v8::PinScope<'s, '_>, data: Vec<u8>) -> v8::Local<'s, v8::Value> {
    let len = data.len();
    let store = v8::ArrayBuffer::new_backing_store_from_vec(data).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, len).unwrap().into()
}

fn checked_view<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<
    (
        v8::Local<'s, v8::Uint8Array>,
        v8::Local<'s, v8::ArrayBuffer>,
    ),
    JsErrorBox,
> {
    let invalid = || JsErrorBox::type_error("Expected attached fixed private Uint8Array");
    let view = v8::Local::<v8::Uint8Array>::try_from(value).map_err(|_| invalid())?;
    let buffer = view.buffer(scope).ok_or_else(invalid)?;
    let store = buffer.get_backing_store();
    if buffer.was_detached() || store.is_shared() || store.is_resizable_by_user_javascript() {
        return Err(invalid());
    }
    if view
        .byte_offset()
        .checked_add(view.byte_length())
        .is_none_or(|end| end > store.len())
    {
        return Err(invalid());
    }
    Ok((view, buffer))
}

fn snapshot(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Vec<u8>, JsErrorBox> {
    let (view, buffer) = checked_view(scope, value)?;
    let len = view.byte_length();
    // Scalar write limits are checked by the shared facade before this hook.
    // Decoding a delivered unbounded whole-file read must not inherit that
    // input staging limit.
    let mut data = Vec::new();
    data.try_reserve_exact(len)
        .map_err(|_| JsErrorBox::from_err(FsAllocationError))?;
    data.resize(len, 0);
    if len <= i32::MAX as usize {
        if view.copy_contents(&mut data) != len {
            return Err(JsErrorBox::type_error("Read buffer changed"));
        }
    } else {
        // V8 copy_contents converts the destination length to i32. A delivered
        // unbounded whole-file read may exceed that range; copy its fixed,
        // private backing store safely rather than panicking at the FFI seam.
        let store = buffer.get_backing_store();
        let start = view.byte_offset();
        let end = start
            .checked_add(len)
            .ok_or_else(|| JsErrorBox::type_error("Read buffer changed"))?;
        let source = store
            .get(start..end)
            .ok_or_else(|| JsErrorBox::type_error("Read buffer changed"))?;
        for (destination, source) in data.iter_mut().zip(source) {
            *destination = source.get();
        }
    }
    Ok(data)
}

#[op2(fast)]
fn op_vael_fs_is_proxy(value: v8::Local<v8::Value>) -> bool {
    value.is_proxy()
}

#[op2]
fn op_vael_fs_bytes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    copy: bool,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let (view, buffer) = checked_view(scope, value)?;
    if copy {
        let data = snapshot(scope, value)?;
        Ok(bytes(scope, data))
    } else {
        Ok(
            v8::Uint8Array::new(scope, buffer, view.byte_offset(), view.byte_length())
                .ok_or_else(|| JsErrorBox::type_error("Read buffer changed"))?
                .into(),
        )
    }
}

#[op2]
fn op_vael_fs_encode<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let text = v8::Local::<v8::String>::try_from(value)
        .map_err(|_| JsErrorBox::type_error("Expected string"))?;
    // Write without REPLACE_INVALID_UTF8: unpaired surrogates produce invalid
    // UTF-8, which is refused rather than silently changed to U+FFFD.
    let mut data = vec![0; text.utf8_length(scope) + 4];
    let len = text.write_utf8_v2(scope, &mut data, v8::WriteFlags::default(), None);
    data.truncate(len);
    if std::str::from_utf8(&data).is_err() {
        return Ok(outcome(
            scope,
            Err(FsError::InvalidUtf8 {
                reason: "invalid text",
            }),
        ));
    }
    Ok(outcome(scope, Ok(Output::Bytes(data))))
}

#[op2]
fn op_vael_fs_decode<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let data = snapshot(scope, value)?;
    let result = String::from_utf8(data)
        .map(|text| Output::Json(text.into()))
        .map_err(|_| FsError::InvalidUtf8 {
            reason: "invalid text",
        });
    Ok(outcome(scope, result))
}

fn output<'s>(scope: &mut v8::PinScope<'s, '_>, value: Output) -> v8::Local<'s, v8::Value> {
    match value {
        Output::Unit => v8::undefined(scope).into(),
        Output::Bytes(data) => bytes(scope, data),
        Output::Json(value) => deno_core::serde_v8::to_v8(scope, value).unwrap(),
    }
}

fn outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<Output, FsError>,
) -> v8::Local<'s, v8::Value> {
    let null = v8::null(scope);
    let object = v8::Object::with_prototype_and_properties(scope, null.into(), &[], &[]);
    set(
        scope,
        object,
        "ok",
        v8::Boolean::new(scope, result.is_ok()).into(),
    );
    match result {
        Ok(value) => {
            let value = output(scope, value);
            set(scope, object, "value", value);
        }
        Err(error) => {
            let name = if matches!(error, FsError::SubdirectoryMove) {
                "SubdirectoryMoveError"
            } else {
                "Error"
            };
            for (key, value) in [
                ("name", name),
                ("code", error.code().as_str()),
                // Never transport raw OS diagnostics or input paths.
                ("message", "Filesystem operation failed"),
            ] {
                let value = v8::String::new(scope, value).unwrap();
                set(scope, object, key, value.into());
            }
        }
    }
    object.into()
}

fn request<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    data: v8::Local<'s, v8::Value>,
) -> Result<Request, JsErrorBox> {
    let mut request: Request = deno_core::serde_v8::from_v8(scope, value)
        .map_err(|_| JsErrorBox::type_error("Invalid filesystem request"))?;
    if !data.is_undefined() {
        request.data = snapshot(scope, data)?;
    }
    Ok(request)
}

#[op2]
fn op_vael_fs_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[string] op: String,
    value: v8::Local<'s, v8::Value>,
    data: v8::Local<'s, v8::Value>,
    #[smi] token: u32,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let request_data = if token != 0 && op == "read" {
        v8::undefined(scope).into()
    } else {
        data
    };
    let request = request(scope, value, request_data)?;
    let backend = &state.borrow::<FsState>().backend;
    let result = if token == 0 {
        backend.dispatch(&op, request, &std::sync::atomic::AtomicBool::new(false))
    } else {
        backend.resource_sync(token, &op, request)
    };
    Ok(outcome(scope, result))
}

#[op2]
fn op_vael_fs_submit<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[string] op: String,
    value: v8::Local<'s, v8::Value>,
    data: v8::Local<'s, v8::Value>,
    #[smi] token: u32,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let undefined = v8::undefined(scope).into();
    let mut request = request(scope, value, undefined)?;
    let input_len = if data.is_undefined() || (token != 0 && op == "read") {
        0
    } else {
        checked_view(scope, data)?.0.byte_length()
    };
    let staged = match op.as_str() {
        "readFile" | "readTextFile" if token == 0 => {
            // Reserve the full staging budget for an unbounded read. It
            // may grow beyond that budget only as the sole buffer job;
            // bounded/small reads can share their declared upper bounds.
            request.options["maxBytes"]
                .as_u64()
                .unwrap_or(32 * 1024 * 1024)
                .min(32 * 1024 * 1024) as usize
        }
        "read" if token != 0 => request.length,
        _ => input_len,
    };
    let fs = state.borrow_mut::<FsState>();
    // Admission precedes the Rust byte copy, not just spawn_blocking. A
    // rejected 33rd MiB must never transiently exceed a full staging budget.
    let permit = match fs.backend.budget(staged) {
        Ok(permit) => permit,
        Err(error) => return Ok(outcome(scope, Err(error))),
    };
    if !data.is_undefined() && !(token != 0 && op == "read") {
        request.data = snapshot(scope, data)?;
    }
    let result = (|| {
        // Acquire on the V8 thread before the job can be queued.
        let lease = if token == 0 {
            None
        } else {
            Some(fs.backend.acquire(token)?)
        };
        let target = if token != 0 && op == "read" {
            let (view, buffer) = checked_view(scope, data).map_err(|_| FsError::BadResource)?;
            Some(ReadTarget {
                view: v8::Global::new(scope, view),
                buffer: v8::Global::new(scope, buffer),
                offset: view.byte_offset(),
                length: view.byte_length(),
            })
        } else {
            None
        };
        let backend = Arc::clone(&fs.backend);
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let work_cancel = Arc::clone(&cancel);
        let driver = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| fs.driver.clone())
            .ok_or(FsError::Io {
                reason: "scheduler unavailable".into(),
                source: None,
            })?;
        fs.next_job = fs.next_job.checked_add(1).ok_or(FsError::BadResource)?;
        let id = fs.next_job;
        fs.backend.register_cancel(id, Arc::clone(&cancel));
        let task = driver.spawn_blocking(move || {
            if let Some(lease) = lease {
                dispatch::resource(lease, &op, request, &work_cancel, true)
            } else {
                backend.dispatch(&op, request, &work_cancel)
            }
        });
        fs.jobs.insert(
            id,
            Job {
                task,
                cancel,
                target,
                permit,
            },
        );
        Ok(Output::Json(id.into()))
    })();
    Ok(outcome(scope, result))
}

struct AsyncOutcome {
    result: Result<Output, FsError>,
    target: Option<ReadTarget>,
    _permit: Option<dispatch::Permit>,
}
impl<'a> ToV8<'a> for AsyncOutcome {
    type Error = JsErrorBox;
    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        if let Some(target) = self.target {
            let view = v8::Local::new(scope, target.view);
            let old_buffer = v8::Local::new(scope, target.buffer);
            let (_, buffer) = checked_view(scope, view.into())?;
            if buffer != old_buffer
                || view.byte_offset() != target.offset
                || view.byte_length() != target.length
            {
                return Err(JsErrorBox::type_error("Read buffer changed"));
            }
        }
        Ok(outcome(scope, self.result))
    }
}

#[op2]
async fn op_vael_fs_join(state: Rc<RefCell<OpState>>, #[smi] id: u32) -> AsyncOutcome {
    // Keep cancellation registered until native completion, including while the
    // join future is pending. Only the task handle is removed from the record.
    let job = state.borrow_mut().borrow_mut::<FsState>().jobs.remove(&id);
    let Some(job) = job else {
        return AsyncOutcome {
            result: Err(FsError::BadResource),
            target: None,
            _permit: None,
        };
    };
    let result = job.task.await.unwrap_or_else(|_| {
        Err(FsError::Io {
            reason: "filesystem worker failed".into(),
            source: None,
        })
    });
    state
        .borrow()
        .borrow::<FsState>()
        .backend
        .unregister_cancel(id);
    AsyncOutcome {
        result,
        target: job.target,
        _permit: Some(job.permit),
    }
}

#[op2(fast)]
fn op_vael_fs_cancel(state: &mut OpState, #[smi] id: u32) {
    state.borrow::<FsState>().backend.cancel(id);
}

#[op2(fast)]
fn op_vael_fs_register<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    receiver: v8::Local<'s, v8::Object>,
    #[smi] token: u32,
) -> Result<(), JsErrorBox> {
    let fs = state.borrow_mut::<FsState>();
    let id: FileHandleId = fs
        .backend
        .id(token)
        .map_err(|_| JsErrorBox::type_error("Invalid filesystem resource"))?;
    let backend = Arc::clone(&fs.backend);
    fs.weak.retain(|weak| !weak.is_empty());
    fs.weak.push(v8::Weak::with_guaranteed_finalizer(
        scope,
        receiver,
        Box::new(move || {
            let _ = backend.table.finalize(id);
            backend.forget(token);
        }),
    ));
    Ok(())
}

deno_core::extension!(
    vaeljs_fs,
    ops = [
        op_vael_fs_is_proxy,
        op_vael_fs_bytes,
        op_vael_fs_encode,
        op_vael_fs_decode,
        op_vael_fs_sync,
        op_vael_fs_submit,
        op_vael_fs_join,
        op_vael_fs_cancel,
        op_vael_fs_register,
    ],
    state = |state| state.put(FsState::new()),
);
