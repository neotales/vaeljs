//! Private QuickJS byte and host I/O operations for the shared stdio factory.

use std::io::{self, Write};

use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{Ctx, Exception, Function, IntoJs, Object, Result, TypedArray, Value};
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

fn length(view: &TypedArray<'_, u8>) -> Outcome<usize> {
    view.as_raw().map(|bytes| bytes.len()).ok_or_else(|| {
        if view.ctx().has_exception() {
            let _ = view.ctx().catch();
        }
        Failure::Detached
    })
}

fn copy_range(view: &TypedArray<'_, u8>, start: usize, end: usize) -> Outcome<Vec<u8>> {
    let length = length(view)?;
    if start > end || end > length {
        return Err(Failure::Argument);
    }
    if end - start > MAX_BYTES {
        return Err(Failure::Limit);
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
    writer.write_all(bytes)?;
    writer.flush()?;
    Ok(bytes.len())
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
    host.set(
        "write",
        Function::new(ctx.clone(), move |ctx, stream: u8, input| {
            let outcome = copy_input(&ctx, input, MAX_BYTES).and_then(|bytes| {
                let result = match (stream, stdout.as_ref(), stderr.as_ref()) {
                    (1, Some(sink), _) | (2, _, Some(sink)) => sink.write_bytes(&bytes),
                    (1, _, _) => write_all(io::stdout().lock(), &bytes),
                    (2, _, _) => write_all(io::stderr().lock(), &bytes),
                    _ => return Err(Failure::Argument),
                };
                result.map_err(|_| Failure::Write)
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
