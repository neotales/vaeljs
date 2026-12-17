//! Private V8 byte and host I/O operations for the shared `vael:stdio` facade.
//! The adapter validates typed-array views natively before copying or reading.
//! See the module declarations for the public stream and error contracts.

use deno_core::OpState;
use deno_core::op2;
use deno_core::v8;
use vaeljs_builtins::stdio::{MAX_BYTES, ReadError, Stdin};

use crate::host_bridge::{HostIoSinks, write_all_retrying};

/// The stream selector passed by the JavaScript wrapper for standard output.
const STDOUT: usize = 1;
/// The stream selector passed by the JavaScript wrapper for standard error.
const STDERR: usize = 2;

/// A documented failure, carried to the JavaScript wrapper as data.
#[derive(Debug)]
struct StdioError {
    code: ErrorCode,
    message: &'static str,
}

impl StdioError {
    fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message: code.message(),
        }
    }
}

/// Stable failure kinds produced by the host side.
///
/// The JavaScript-only codes (`VAEL_STDIO_CLOSED`, `VAEL_STDIO_ENDED`, and
/// `VAEL_STDIO_NOT_MEMORY`) are constructed in the shared facade; they never come from an
/// op because the wrapper checks them before calling one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ErrorCode {
    /// The value is not an accepted JavaScript type, reported as `TypeError`.
    Type,
    /// `stdin.readSync` accepts only a `Uint8Array` target.
    ReadTargetType,
    Detached,
    Limit,
    Argument,
    Write,
    Unavailable,
    Read,
}

impl ErrorCode {
    fn js_class(self) -> &'static str {
        match self {
            Self::Type | Self::ReadTargetType => "TypeError",
            _ => "StdioError",
        }
    }

    fn as_str(self) -> Option<&'static str> {
        match self {
            Self::Type | Self::ReadTargetType => None,
            Self::Detached => Some("VAEL_STDIO_DETACHED"),
            Self::Limit => Some("VAEL_STDIO_LIMIT"),
            Self::Argument => Some("VAEL_STDIO_ARGUMENT"),
            Self::Write => Some("VAEL_STDIO_WRITE"),
            Self::Unavailable => Some("VAEL_STDIO_UNAVAILABLE"),
            Self::Read => Some("VAEL_STDIO_READ"),
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Type => "argument must be an attached Uint8Array or a string",
            Self::ReadTargetType => "readSync target must be an attached, nonempty Uint8Array",
            Self::Detached => "the Uint8Array buffer is detached",
            Self::Limit => "byte data exceeds the stdio size limit",
            Self::Argument => "invalid stdio argument",
            Self::Write => "cannot write to the standard stream",
            Self::Unavailable => "standard input is unavailable",
            Self::Read => "cannot read from standard input",
        }
    }
}

/// Which process descriptor a host write targets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    /// Reads the selector without consulting JavaScript hooks.
    fn from_value<'s>(
        scope: &v8::PinScope<'s, '_>,
        value: v8::Local<'s, v8::Value>,
    ) -> Result<Self, StdioError> {
        match integer(scope, value) {
            Some(STDOUT) => Ok(Self::Stdout),
            Some(STDERR) => Ok(Self::Stderr),
            _ => Err(StdioError::new(ErrorCode::Argument)),
        }
    }

    /// Writes every byte and flushes without exposing host error text. A
    /// closed pipe or disconnected reader is treated as benign, matching the
    /// CLI's own broken-pipe convention and Node's console.
    fn write_with_sinks(
        self,
        sinks: Option<&HostIoSinks>,
        bytes: &[u8],
    ) -> Result<usize, StdioError> {
        let result = match (self, sinks) {
            (Self::Stdout, Some(sinks)) if sinks.stdout.is_some() => sinks.write_stdout(bytes),
            (Self::Stderr, Some(sinks)) if sinks.stderr.is_some() => sinks.write_stderr(bytes),
            (Self::Stdout, _) => write_all_retrying(std::io::stdout().lock(), bytes),
            (Self::Stderr, _) => write_all_retrying(std::io::stderr().lock(), bytes),
        };
        match result {
            Ok(()) => Ok(bytes.len()),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::NotConnected
                        | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                Ok(bytes.len())
            }
            Err(_) => Err(StdioError::new(ErrorCode::Write)),
        }
    }
}

/// A validated `Uint8Array` and its byte length.
struct View<'s> {
    view: v8::Local<'s, v8::Uint8Array>,
    length: usize,
}

/// Validates a JavaScript value as an attached `Uint8Array`.
///
/// V8's internal type check is used directly, so `Symbol.hasInstance`,
/// `byteLength` getters, and proxy traps written in JavaScript are never
/// consulted. A detached view is rejected rather than treated as empty. Shared
/// and resizable backing buffers are accepted because no JavaScript runs between
/// reading the length and copying the bytes.
fn checked_view<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<View<'s>, StdioError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(StdioError::new(ErrorCode::Type));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(StdioError::new(ErrorCode::Detached));
    };
    if buffer.was_detached() {
        return Err(StdioError::new(ErrorCode::Detached));
    }
    let length = view.byte_length();
    Ok(View { view, length })
}

/// Copies the validated view's bytes into a new buffer.
///
/// The caller checks `length` against the relevant bound first, so an oversized
/// input is rejected without allocating or copying it.
fn copy_view(view: &View<'_>) -> Result<Vec<u8>, StdioError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(view.length)
        .map_err(|_| StdioError::new(ErrorCode::Limit))?;
    bytes.resize(view.length, 0);
    let written = view.view.copy_contents(&mut bytes);
    if written != view.length {
        // No JavaScript runs during this op, so the view cannot have changed.
        // A short copy would mean V8 considers it detached or out of bounds.
        return Err(StdioError::new(ErrorCode::Detached));
    }
    Ok(bytes)
}

/// Copies `[start, end)` out of a validated view.
///
/// The subview is built with V8's native constructor, not by calling
/// `%TypedArray%.prototype.subarray`, so `Symbol.species`, a replaced
/// `constructor`, and prototype methods cannot run JavaScript or observe the
/// backing buffer. `checked_view` has already rejected a detached buffer, and
/// no JavaScript runs before the copy.
fn copy_range<'s>(
    scope: &v8::PinScope<'s, '_>,
    view: &View<'s>,
    start: usize,
    end: usize,
) -> Result<Vec<u8>, StdioError> {
    if start > end || end > view.length {
        return Err(StdioError::new(ErrorCode::Argument));
    }
    let length = end - start;
    // The public paths never ask for more than MAX_BYTES, and this keeps a
    // direct op call from reaching `copy_contents`, which takes a 32-bit length,
    // with a larger range.
    if length > MAX_BYTES {
        return Err(StdioError::new(ErrorCode::Limit));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| StdioError::new(ErrorCode::Limit))?;
    bytes.resize(length, 0);
    if length == 0 {
        return Ok(bytes);
    }
    let Some(buffer) = view.view.buffer(scope) else {
        return Err(StdioError::new(ErrorCode::Detached));
    };
    let offset = view
        .view
        .byte_offset()
        .checked_add(start)
        .ok_or_else(|| StdioError::new(ErrorCode::Argument))?;
    let Some(subview) = v8::Uint8Array::new(scope, buffer, offset, length) else {
        return Err(StdioError::new(ErrorCode::Limit));
    };
    let written = subview.copy_contents(&mut bytes);
    if written != length {
        // No JavaScript runs during this op, so a short copy means V8 considers
        // the view detached or out of bounds after `byte_length`.
        return Err(StdioError::new(ErrorCode::Detached));
    }
    Ok(bytes)
}

/// Reads a non-negative integer without running JavaScript coercion.
fn integer<'s>(scope: &v8::PinScope<'s, '_>, value: v8::Local<'s, v8::Value>) -> Option<usize> {
    if !value.is_number() {
        return None;
    }
    let number = value.number_value(scope)?;
    if !number.is_finite() || number.trunc() != number || number < 0.0 {
        return None;
    }
    Some(number as usize)
}

/// Reads the maximum accepted length, clamped to [`MAX_BYTES`].
///
/// The wrapper passes the remaining capacity, so a direct call to the op cannot
/// raise the documented bound.
fn checked_max_length<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<usize, StdioError> {
    let length = integer(scope, value).ok_or_else(|| StdioError::new(ErrorCode::Argument))?;
    if length > MAX_BYTES {
        return Err(StdioError::new(ErrorCode::Limit));
    }
    Ok(length)
}

/// Copies a `Uint8Array` or a string, rejecting anything larger than
/// `max_length` before allocating.
fn copy_input<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    max_length: usize,
) -> Result<Vec<u8>, StdioError> {
    if value.is_string() {
        return copy_string(scope, value, max_length);
    }
    let view = checked_view(scope, value)?;
    if view.length > max_length {
        return Err(StdioError::new(ErrorCode::Limit));
    }
    copy_view(&view)
}

/// Encodes a string as UTF-8 without a JavaScript encoder.
///
/// Untranslatable lone surrogates become U+FFFD, matching the usual JavaScript
/// UTF-8 encoder. The UTF-8 length is checked before the buffer is allocated.
fn copy_string<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    max_length: usize,
) -> Result<Vec<u8>, StdioError> {
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(StdioError::new(ErrorCode::Type));
    };
    let length = string.utf8_length(scope);
    if length > max_length {
        return Err(StdioError::new(ErrorCode::Limit));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| StdioError::new(ErrorCode::Limit))?;
    bytes.resize(length, 0);
    let written =
        string.write_utf8_v2(scope, &mut bytes, v8::WriteFlags::kReplaceInvalidUtf8, None);
    if written != length {
        return Err(StdioError::new(ErrorCode::Limit));
    }
    Ok(bytes)
}

/// Creates the null-prototype result object the JavaScript wrapper reads.
///
/// A null prototype means a script cannot intercept these property writes or
/// reads through `Object.prototype`.
fn response<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let Some(key) = v8::String::new(scope, name) else {
        return;
    };
    object.create_data_property(scope, key.into(), value);
}

fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) {
    let Some(value) = v8::String::new(scope, value) else {
        return;
    };
    set(scope, object, name, value.into());
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: StdioError,
) {
    set(scope, object, "ok", v8::Boolean::new(scope, false).into());
    set_string(scope, object, "name", error.code.js_class());
    if let Some(code) = error.code.as_str() {
        set_string(scope, object, "code", code);
    }
    set_string(scope, object, "message", error.message);
}

/// Wraps a Rust byte vector as a `Uint8Array` that owns its backing store.
fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length)
}

/// Returns copied bytes with the exact length the wrapper uses for accounting.
fn copy_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<Vec<u8>, StdioError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(bytes) => {
            let length = bytes.len();
            match bytes_to_v8(scope, bytes) {
                Some(value) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", value.into());
                    set(
                        scope,
                        object,
                        "length",
                        v8::Number::new(scope, length as f64).into(),
                    );
                }
                None => set_failure(scope, object, StdioError::new(ErrorCode::Limit)),
            }
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

/// Returns a byte count.
fn number_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<usize, StdioError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(value) => {
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set(
                scope,
                object,
                "value",
                v8::Number::new(scope, value as f64).into(),
            );
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

/// Copies an attached `Uint8Array`, or UTF-8 encodes a string, with a bound.
#[op2]
fn op_vael_stdio_copy<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    max_length: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let max_length = checked_max_length(scope, max_length)?;
        copy_input(scope, value, max_length)
    })();
    copy_outcome(scope, result)
}

/// Validates an attached `Uint8Array` and returns its byte length.
///
/// `Readable.readSync` uses this on its target before copying into it, so the
/// empty-target rule and the detached-view rejection are decided without
/// consulting JavaScript properties.
#[op2]
fn op_vael_stdio_view_length<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = checked_view(scope, value).map(|view| view.length);
    number_outcome(scope, result)
}

/// Copies a byte range into a fresh `Uint8Array`.
///
/// `Readable.readSync` uses this on its private snapshot and `toUint8Array` uses
/// it on the writer's coalesced buffer. The bounds are validated here, and the
/// copy is native, so no `Symbol.species` lookup or prototype method runs.
#[op2]
fn op_vael_stdio_slice<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    start: v8::Local<'s, v8::Value>,
    end: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let view = checked_view(scope, value)?;
        let start = integer(scope, start).ok_or_else(|| StdioError::new(ErrorCode::Argument))?;
        let end = integer(scope, end).ok_or_else(|| StdioError::new(ErrorCode::Argument))?;
        if start > end || end > view.length {
            return Err(StdioError::new(ErrorCode::Argument));
        }
        copy_range(scope, &view, start, end)
    })();
    copy_outcome(scope, result)
}

/// Validates a chunk and writes it to the configured stdout or stderr.
#[op2]
fn op_vael_stdio_write<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    stream: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let stream = Stream::from_value(scope, stream)?;
        let bytes = copy_input(scope, value, MAX_BYTES)?;
        let sinks = state.try_borrow::<HostIoSinks>();
        stream.write_with_sinks(sinks, &bytes)
    })();
    number_outcome(scope, result)
}

/// Writes an attached `Uint8Array` directly without first copying it into a
/// Rust `Vec`. The JavaScript wrapper validates the view and length through
/// `op_vael_stdio_view_length` immediately before calling this op, and no
/// JavaScript runs in between, so the borrowed bytes stay valid for the write.
#[op2]
fn op_vael_stdio_write_bytes<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    stream: v8::Local<'s, v8::Value>,
    #[buffer] bytes: &[u8],
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let stream = Stream::from_value(scope, stream)?;
        if bytes.len() > MAX_BYTES {
            return Err(StdioError::new(ErrorCode::Limit));
        }
        let sinks = state.try_borrow::<HostIoSinks>();
        stream.write_with_sinks(sinks, bytes)
    })();
    number_outcome(scope, result)
}

/// Validates the full view before checking for or consuming host input.
#[op2]
fn op_vael_stdio_read<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &OpState,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let length = checked_view(scope, value)
            .map_err(|error| match error.code {
                ErrorCode::Type => StdioError::new(ErrorCode::ReadTargetType),
                _ => error,
            })?
            .length;
        if length == 0 {
            return Err(StdioError::new(ErrorCode::Argument));
        }
        if length > MAX_BYTES {
            return Err(StdioError::new(ErrorCode::Limit));
        }
        let reader = state
            .try_borrow::<Stdin>()
            .ok_or_else(|| StdioError::new(ErrorCode::Unavailable))?;
        reader.read(length).map_err(|error| {
            StdioError::new(match error {
                ReadError::Limit => ErrorCode::Limit,
                ReadError::Empty => ErrorCode::Argument,
                ReadError::Read => ErrorCode::Read,
            })
        })
    })();
    copy_outcome(scope, result)
}

deno_core::extension!(
    vaeljs_stdio,
    ops = [
        op_vael_stdio_copy,
        op_vael_stdio_view_length,
        op_vael_stdio_slice,
        op_vael_stdio_write,
        op_vael_stdio_write_bytes,
        op_vael_stdio_read
    ],
    docs = "Synchronous byte-copy, range-copy, and process-standard-stream ops behind `Vael.getBuiltInModule(\"vael:stdio\")`."
);

#[cfg(test)]
mod tests {
    use super::MAX_BYTES;
    use crate::host_bridge::write_all_retrying;

    /// A writer that accepts nothing must fail instead of spinning forever.
    #[test]
    fn a_zero_length_write_is_an_error() {
        struct Refusing;
        impl std::io::Write for Refusing {
            fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize> {
                Ok(0)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let error = write_all_retrying(Refusing, b"bytes").expect_err("zero must fail");
        assert_eq!(error.kind(), std::io::ErrorKind::WriteZero);
    }

    /// The documented bound is a plain literal in both languages.
    #[test]
    fn max_bytes_matches_the_javascript_constant() {
        assert_eq!(MAX_BYTES, 8_388_608);
    }
}
