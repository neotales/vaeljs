//! Worker-pool helper shared by OS, unix, and facade async bindings.
//!
//! Kept out of `nss_limit` so `vael-os-facades` can dispatch coded jobs without
//! compiling the NSS permit pool.

use rquickjs::{Ctx, Result, Value};

use crate::native::{make_coded_error, throw_coded_error};

/// Error that can be rejected from a worker job with a stable code.
pub(crate) trait IntoCodedError: Send + 'static {
    fn error_code(&self) -> &'static str;
    fn error_message(&self) -> String;
}

/// Runs `work` on the Lite worker pool and resolves `convert` on the JS thread.
pub(crate) fn run_async<'js, F, T, E>(
    ctx: &Ctx<'js>,
    system_code: &'static str,
    work: F,
    convert: impl for<'c> FnOnce(&Ctx<'c>, T) -> Result<Value<'c>> + Send + 'static,
) -> Result<Value<'js>>
where
    F: FnOnce() -> std::result::Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: IntoCodedError,
{
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut reactor = state.reactor.borrow_mut();
    let completions = reactor.completions_handle();
    let (op_id, promise) = reactor.create_promise(ctx, false, None)?;
    let job = Box::new(move || {
        let res = work();
        completions.push_resolve(
            op_id,
            Box::new(move |ctx| match res {
                Ok(val) => Ok(crate::reactor::JsOutcome::Resolve(convert(ctx, val)?)),
                Err(err) => Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                    ctx,
                    None,
                    err.error_code(),
                    &err.error_message(),
                )?)),
            }),
        );
    });
    if let Err(err) = reactor.spawn_worker(job) {
        let _ = reactor.cancel_op(op_id);
        let msg = match err {
            crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
            crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
        };
        return Err(throw_coded_error(ctx, None, system_code, msg));
    }
    Ok(promise.into_value())
}
