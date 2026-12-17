//! Private QuickJS byte and host I/O operations for the shared stdio factory.

use std::io::{self, Write};

use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{Ctx, Exception, Function, IntoJs, Object, Result, TypedArray, Value, qjs};
use vaeljs_builtins::stdio::{EXPORTS, FACTORY_SOURCE, MAX_BYTES, ReadError, SPECIFIER, Stdin};

use crate::native::{BoundedStringError, js_string_to_bounded_utf8};
use crate::runtime::StdoutSink;

#[derive(Clone, Copy)]
enum Failure {
    Type,
    ReadTargetType,
    Detached,
    Limit,
    Argument,
    Write,
    Unavailable,
    Read,
}

impl Failure {
    fn details(self) -> (&'static str, &'static str) {
        match self {
            Self::Type => ("", "argument must be an attached Uint8Array or a string"),
            Self::ReadTargetType => (
                "",
                "readSync target must be an attached, nonempty Uint8Array",
            ),
            Self::Detached => (
                "VAEL_STDIO_DETACHED",
                "the Uint8Array buffer is detached or out of bounds",
            ),
            Self::Limit => ("VAEL_STDIO_LIMIT", "byte data exceeds the stdio size limit"),
            Self::Argument => ("VAEL_STDIO_ARGUMENT", "invalid stdio argument"),
            Self::Write => ("VAEL_STDIO_WRITE", "cannot write to the standard stream"),
            Self::Unavailable => ("VAEL_STDIO_UNAVAILABLE", "standard input is unavailable"),
            Self::Read => ("VAEL_STDIO_READ", "cannot read from standard input"),
        }
    }
}

type Outcome<T> = std::result::Result<T, Failure>;

fn view<'js>(value: Value<'js>) -> Outcome<TypedArray<'js, u8>> {
    TypedArray::from_value(value).map_err(|_| Failure::Type)
}

/// Returns whether a typed array's backing buffer is actually detached.
///
/// `TypedArray::as_raw` returns `None` for both a detached buffer and an
/// out-of-bounds view over a live resizable buffer (QuickJS reports one error
/// for both). Reading the backing buffer through the property and checking
/// `JS_GetArrayBuffer` distinguishes them: only a detached buffer sets a
/// pending exception.
fn backing_buffer_is_detached(view: &TypedArray<'_, u8>) -> bool {
    let ctx = view.ctx();
    let raw_ctx = ctx.as_raw().as_ptr();
    // `JS_GetTypedArrayBuffer` reads the internal buffer slot. It does not look
    // up the public `buffer` property, so a shadowed getter cannot run. It
    // throws for both a detached buffer and an out-of-bounds view; only a
    // detached backing store makes `JS_GetArrayBuffer` fail.
    let mut byte_offset: qjs::size_t = 0;
    let buffer = unsafe {
        qjs::JS_GetTypedArrayBuffer(
            raw_ctx,
            view.as_value().as_raw(),
            &mut byte_offset,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if unsafe { qjs::JS_IsException(buffer) } {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        // `JS_GetTypedArrayBuffer` throws for both a detached buffer and an
        // out-of-bounds view. Distinguish them with the bootstrap-captured
        // intrinsic getter, never by walking `TypedArray.prototype` at call time.
        return captured_buffer_is_detached(view);
    }
    let result = if unsafe { qjs::JS_IsArrayBuffer(buffer) } {
        let mut size = 0;
        let ptr = unsafe { qjs::JS_GetArrayBuffer(raw_ctx, &mut size, buffer) };
        let detached = ptr.is_null() && ctx.has_exception();
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        detached
    } else {
        true
    };
    unsafe { qjs::JS_FreeValue(raw_ctx, buffer) };
    result
}

fn captured_buffer_is_detached(view: &TypedArray<'_, u8>) -> bool {
    let ctx = view.ctx();
    let Some(state) = ctx.userdata::<crate::vael::VaelState>() else {
        return true;
    };
    let Some(getter) = state.typed_array_buffer_get.clone() else {
        return true;
    };
    let Ok(getter) = getter.restore(ctx) else {
        return true;
    };
    let raw_ctx = ctx.as_raw().as_ptr();
    let buffer = unsafe {
        qjs::JS_Call(
            raw_ctx,
            getter.as_raw(),
            view.as_value().as_raw(),
            0,
            std::ptr::null_mut(),
        )
    };
    if unsafe { qjs::JS_IsException(buffer) } {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return true;
    }
    let detached = if unsafe { qjs::JS_IsArrayBuffer(buffer) } {
        let mut size = 0;
        let ptr = unsafe { qjs::JS_GetArrayBuffer(raw_ctx, &mut size, buffer) };
        let detached = ptr.is_null() && ctx.has_exception();
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        detached
    } else {
        false
    };
    unsafe { qjs::JS_FreeValue(raw_ctx, buffer) };
    detached
}

/// Returns the view's byte length. An out-of-bounds view over a live resizable
/// buffer is an empty view (`0`), matching V8; a detached buffer is
/// `VAEL_STDIO_DETACHED` on both engines.
fn length(view: &TypedArray<'_, u8>) -> Outcome<usize> {
    match view.as_raw() {
        Some(bytes) => Ok(bytes.len()),
        None => {
            if view.ctx().has_exception() {
                let _ = view.ctx().catch();
            }
            if backing_buffer_is_detached(view) {
                Err(Failure::Detached)
            } else {
                Ok(0)
            }
        }
    }
}

fn copy_range(view: &TypedArray<'_, u8>, start: usize, end: usize) -> Outcome<Vec<u8>> {
    let length = length(view)?;
    if start > end || end > length {
        return Err(Failure::Argument);
    }
    if end - start > MAX_BYTES {
        return Err(Failure::Limit);
    }
    if end == start {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    out.try_reserve_exact(end - start)
        .map_err(|_| Failure::Limit)?;
    // No JS or host callbacks while borrowing engine memory. The copy uses
    // the native view range and never consults a JS constructor or species.
    let bytes = unsafe { view.as_bytes() }.ok_or(Failure::Detached)?;
    out.extend_from_slice(&bytes[start..end]);
    Ok(out)
}

fn copy_input<'js>(ctx: &Ctx<'js>, input: Value<'js>, cap: usize) -> Outcome<Vec<u8>> {
    if cap > MAX_BYTES {
        return Err(Failure::Limit);
    }
    if input.is_string() {
        return js_string_to_bounded_utf8(ctx, &input, cap)
            .map(String::into_bytes)
            .map_err(|error| match error {
                BoundedStringError::NotString => Failure::Type,
                BoundedStringError::TooLarge | BoundedStringError::Engine => Failure::Limit,
            });
    }
    let view = view(input)?;
    let len = length(&view)?;
    if len > cap {
        return Err(Failure::Limit);
    }
    copy_range(&view, 0, len)
}

fn response<'js, T: IntoJs<'js>>(
    ctx: &Ctx<'js>,
    outcome: Outcome<T>,
    length: Option<usize>,
) -> Result<Object<'js>> {
    let result = Object::new_proto(ctx.clone(), None)?;
    match outcome {
        Ok(value) => {
            result.set("ok", true)?;
            result.set("value", value)?;
            if let Some(length) = length {
                result.set("length", length)?;
            }
        }
        Err(error) => {
            let (code, message) = error.details();
            result.set("ok", false)?;
            result.set(
                "name",
                if code.is_empty() {
                    "TypeError"
                } else {
                    "StdioError"
                },
            )?;
            result.set("code", code)?;
            result.set("message", message)?;
        }
    }
    Ok(result)
}

fn bytes_response<'js>(ctx: &Ctx<'js>, outcome: Outcome<Vec<u8>>) -> Result<Object<'js>> {
    let bytes = match outcome {
        Ok(bytes) => bytes,
        Err(error) => return response::<Value<'js>>(ctx, Err(error), None),
    };
    let length = bytes.len();
    let array = TypedArray::new(ctx.clone(), bytes)?;
    response(ctx, Ok(array), Some(length))
}

fn read(input: Option<&Stdin>, target: Value<'_>) -> Outcome<Vec<u8>> {
    let target = TypedArray::from_value(target).map_err(|_| Failure::ReadTargetType)?;
    let len = length(&target)?;
    if len == 0 {
        return Err(Failure::Argument);
    }
    if len > MAX_BYTES {
        return Err(Failure::Limit);
    }
    input
        .ok_or(Failure::Unavailable)?
        .read(len)
        .map_err(|error| match error {
            ReadError::Limit => Failure::Limit,
            ReadError::Empty => Failure::Argument,
            ReadError::Read => Failure::Read,
        })
}

fn write_all(mut writer: impl Write, bytes: &[u8]) -> io::Result<usize> {
    crate::runtime::write_all_retrying(&mut writer, bytes)?;
    writer.flush()?;
    Ok(bytes.len())
}

fn write_failure_is_benign(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected | io::ErrorKind::ConnectionReset
    )
}

fn write_stream_bytes(
    stream: u8,
    bytes: &[u8],
    stdout: Option<&StdoutSink>,
    stderr: Option<&StdoutSink>,
) -> Outcome<usize> {
    let length = bytes.len();
    if length > MAX_BYTES {
        return Err(Failure::Limit);
    }
    let result = match (stream, stdout, stderr) {
        (1, Some(sink), _) | (2, _, Some(sink)) => sink.write_bytes(bytes),
        (1, _, _) => write_all(io::stdout().lock(), bytes),
        (2, _, _) => write_all(io::stderr().lock(), bytes),
        _ => return Err(Failure::Argument),
    };
    match result {
        Ok(_) => Ok(length),
        Err(error) if write_failure_is_benign(&error) => Ok(length),
        Err(_) => Err(Failure::Write),
    }
}

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    stdin: Option<Stdin>,
    stdout: Option<&StdoutSink>,
    stderr: Option<&StdoutSink>,
) -> Result<Object<'js>> {
    let host = Object::new_proto(ctx.clone(), None)?;
    host.set(
        "copy",
        Function::new(ctx.clone(), |ctx, input, cap: usize| {
            bytes_response(&ctx, copy_input(&ctx, input, cap))
        })?,
    )?;
    host.set(
        "viewLength",
        Function::new(ctx.clone(), |ctx, input| {
            response(&ctx, view(input).and_then(|view| length(&view)), None)
        })?,
    )?;
    host.set(
        "slice",
        Function::new(ctx.clone(), |ctx, input, start: usize, end: usize| {
            bytes_response(
                &ctx,
                view(input).and_then(|view| copy_range(&view, start, end)),
            )
        })?,
    )?;
    host.set(
        "read",
        Function::new(ctx.clone(), move |ctx, target| {
            bytes_response(&ctx, read(stdin.as_ref(), target))
        })?,
    )?;
    let stdout = stdout.cloned();
    let stderr = stderr.cloned();
    let stdout_bytes = stdout.clone();
    let stderr_bytes = stderr.clone();
    host.set(
        "write",
        Function::new(ctx.clone(), move |ctx, stream: u8, input| {
            let outcome = copy_input(&ctx, input, MAX_BYTES).and_then(|bytes| {
                write_stream_bytes(stream, &bytes, stdout.as_ref(), stderr.as_ref())
            });
            response(&ctx, outcome, None)
        })?,
    )?;
    host.set(
        "writeBytes",
        Function::new(ctx.clone(), move |ctx, stream: u8, input| {
            let outcome = view(input).and_then(|view| {
                let length = length(&view)?;
                if length > MAX_BYTES {
                    return Err(Failure::Limit);
                }
                if length == 0 {
                    return write_stream_bytes(
                        stream,
                        &[],
                        stdout_bytes.as_ref(),
                        stderr_bytes.as_ref(),
                    );
                }
                let Some(raw) = view.as_raw() else {
                    return Err(Failure::Detached);
                };
                // SAFETY: the typed array owns its backing store for the
                // duration of this host call, and no JS runs while writing.
                let bytes = unsafe { raw.as_ref() };
                write_stream_bytes(stream, bytes, stdout_bytes.as_ref(), stderr_bytes.as_ref())
            });
            response(&ctx, outcome, None)
        })?,
    )?;
    let factory: Function<'js> = ctx.eval(FACTORY_SOURCE)?;
    factory.call((host, MAX_BYTES))
}

pub(super) struct StdioModule;

impl ModuleDef for StdioModule {
    fn declare(declare: &Declarations<'_>) -> Result<()> {
        for &name in EXPORTS {
            declare.declare(name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        let object = crate::vael::resolve_builtin(ctx, SPECIFIER)?
            .and_then(Value::into_object)
            .ok_or_else(|| Exception::throw_type(ctx, "vael:stdio is unavailable"))?;
        for &name in EXPORTS {
            exports.export(name, object.get::<_, Value<'js>>(name)?)?;
        }
        Ok(())
    }
}
