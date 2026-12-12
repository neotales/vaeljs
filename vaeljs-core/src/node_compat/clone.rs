use std::cell::RefCell;
use std::rc::Rc;

use deno_core::{op2, v8};
use v8::{ValueDeserializerHelper as _, ValueSerializerHelper as _};

use super::NodeOpError;

const MAX_BYTES: usize = 32 * 1024 * 1024;

struct WriteView {
    buffer_prototype: Option<v8::Global<v8::Object>>,
}

fn clone_error(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    if let Some(text) = v8::String::new(scope, message) {
        let error = v8::Exception::error(scope, text);
        scope.throw_exception(error);
    }
}

// Node's DefaultSerializer encodes only the view's visible bytes, not the
// remainder of its backing buffer. Indices are part of Node's wire format.
impl v8::ValueSerializerImpl for WriteView {
    fn throw_data_clone_error<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        message: v8::Local<'s, v8::String>,
    ) {
        let error = v8::Exception::error(scope, message);
        scope.throw_exception(error);
    }

    fn write_host_object<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        object: v8::Local<'s, v8::Object>,
        writer: &dyn v8::ValueSerializerHelper,
    ) -> Option<bool> {
        let value: v8::Local<v8::Value> = object.into();
        let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) else {
            clone_error(scope, "Unsupported host object");
            return None;
        };
        let is_buffer = value.is_uint8_array()
            && self.buffer_prototype.as_ref().is_some_and(|prototype| {
                object.get_prototype(scope) == Some(v8::Local::new(scope, prototype).into())
            });
        let kind = if is_buffer {
            10
        } else {
            [
                value.is_int8_array(),
                value.is_uint8_array(),
                value.is_uint8_clamped_array(),
                value.is_int16_array(),
                value.is_uint16_array(),
                value.is_int32_array(),
                value.is_uint32_array(),
                value.is_float32_array(),
                value.is_float64_array(),
                value.is_data_view(),
                false,
                value.is_big_int64_array(),
                value.is_big_uint64_array(),
                value.is_float16_array(),
            ]
            .iter()
            .position(|&matches| matches)? as u32
        };
        if view.byte_length() > MAX_BYTES {
            clone_error(scope, "Serialized view exceeds 32 MiB");
            return None;
        }
        let mut bytes = vec![0; view.byte_length()];
        if view.copy_contents(&mut bytes) != bytes.len() {
            clone_error(scope, "Cannot serialize a detached view");
            return None;
        }
        writer.write_uint32(kind);
        writer.write_uint32(bytes.len() as u32);
        writer.write_raw_bytes(&bytes);
        Some(true)
    }
}

struct ReadView {
    buffer_prototype: v8::Global<v8::Object>,
    // rusty_v8's deserializer retains the slice's pointer. The delegate
    // owns the same immutable allocation for the lifetime of the C++ reader.
    _input: Rc<[u8]>,
}

impl v8::ValueDeserializerImpl for ReadView {
    fn read_host_object<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        reader: &dyn v8::ValueDeserializerHelper,
    ) -> Option<v8::Local<'s, v8::Object>> {
        let mut kind = 0;
        let mut length = 0;
        if !reader.read_uint32(&mut kind) || !reader.read_uint32(&mut length) {
            return None;
        }
        let bytes = reader.read_raw_bytes(length as usize)?;
        let width = *[1, 1, 1, 2, 2, 4, 4, 4, 8, 1, 1, 8, 8, 2].get(kind as usize)?;
        if bytes.len() % width != 0 {
            return None;
        }
        let length = bytes.len() / width;
        let backing = v8::ArrayBuffer::new_backing_store_from_vec(bytes.to_vec()).make_shared();
        let buffer = v8::ArrayBuffer::with_backing_store(scope, &backing);
        let view = match kind {
            0 => v8::Int8Array::new(scope, buffer, 0, length)?.into(),
            1 | 10 => {
                let view = v8::Uint8Array::new(scope, buffer, 0, length)?;
                if kind == 10 {
                    let prototype = v8::Local::new(scope, &self.buffer_prototype);
                    view.set_prototype(scope, prototype.into())?;
                }
                view.into()
            }
            2 => v8::Uint8ClampedArray::new(scope, buffer, 0, length)?.into(),
            3 => v8::Int16Array::new(scope, buffer, 0, length)?.into(),
            4 => v8::Uint16Array::new(scope, buffer, 0, length)?.into(),
            5 => v8::Int32Array::new(scope, buffer, 0, length)?.into(),
            6 => v8::Uint32Array::new(scope, buffer, 0, length)?.into(),
            7 => v8::Float32Array::new(scope, buffer, 0, length)?.into(),
            8 => v8::Float64Array::new(scope, buffer, 0, length)?.into(),
            9 => v8::DataView::new(scope, buffer, 0, length).into(),
            11 => v8::BigInt64Array::new(scope, buffer, 0, length)?.into(),
            12 => v8::BigUint64Array::new(scope, buffer, 0, length)?.into(),
            13 => {
                let view = v8::Float16Array::new(scope, buffer, 0, length)?;
                // SAFETY: Float16Array is a V8 Object; this release of
                // rusty_v8 does not expose the safe upcast for this subtype.
                unsafe { v8::Local::<v8::Object>::cast_unchecked(view) }
            }
            _ => return None,
        };
        Some(view)
    }
}

enum CloneState {
    Writing {
        writer: v8::ValueSerializer<'static>,
        // None means a value write failed after possibly assigning object IDs.
        output: Option<Vec<u8>>,
    },
    Reading(v8::ValueDeserializer<'static>),
}

pub(super) struct NativeClone(RefCell<CloneState>);

// SAFETY: contains only Rust-owned data and V8 Global handles, not cppgc edges.
unsafe impl v8::cppgc::GarbageCollected for NativeClone {
    fn trace(&self, _: &mut v8::cppgc::Visitor) {}
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"NodeV8Clone"
    }
}

fn invalid() -> NodeOpError {
    NodeOpError::range_err(None, "Invalid or oversized serialization data")
}

#[op2]
#[cppgc]
pub(super) fn op_node_v8_writer(
    scope: &mut v8::PinScope<'_, '_>,
    prototype: v8::Local<v8::Object>,
    default_views: bool,
) -> NativeClone {
    let delegate = WriteView {
        buffer_prototype: default_views.then(|| v8::Global::new(scope, prototype)),
    };
    let writer = v8::ValueSerializer::new(scope, Box::new(delegate));
    writer.set_treat_array_buffer_views_as_host_objects(default_views);
    NativeClone(RefCell::new(CloneState::Writing {
        writer,
        output: Some(Vec::new()),
    }))
}

#[op2]
#[cppgc]
pub(super) fn op_node_v8_reader(
    scope: &mut v8::PinScope<'_, '_>,
    #[buffer] bytes: &[u8],
    prototype: v8::Local<v8::Object>,
) -> Result<NativeClone, NodeOpError> {
    if bytes.len() > MAX_BYTES {
        return Err(invalid());
    }
    let input: Rc<[u8]> = Rc::from(bytes);
    let delegate = ReadView {
        buffer_prototype: v8::Global::new(scope, prototype),
        _input: Rc::clone(&input),
    };
    let reader = v8::ValueDeserializer::new(scope, Box::new(delegate), &input);
    Ok(NativeClone(RefCell::new(CloneState::Reading(reader))))
}

#[op2(reentrant)]
pub(super) fn op_node_v8_clone<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    #[cppgc] handle: &NativeClone,
    #[string] action: &str,
    value: v8::Local<'s, v8::Value>,
    first: f64,
    second: f64,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let mut busy = handle.0.try_borrow_mut().map_err(|_| invalid())?;
    let context = scope.get_current_context();
    match &mut *busy {
        CloneState::Writing { writer, output } => {
            let bytes = output.as_mut().ok_or_else(invalid)?;
            match action {
                "release" => return byte_result(scope, std::mem::take(bytes)),
                "transfer" => writer
                    .transfer_array_buffer(first as u32, value.try_into().map_err(|_| invalid())?),
                "bytes" => {
                    let view =
                        v8::Local::<v8::ArrayBufferView>::try_from(value).map_err(|_| invalid())?;
                    let start = bytes.len();
                    let end = start.checked_add(view.byte_length()).ok_or_else(invalid)?;
                    if end > MAX_BYTES {
                        return Err(invalid());
                    }
                    bytes.resize(end, 0);
                    if view.copy_contents(&mut bytes[start..]) != end - start {
                        bytes.truncate(start);
                        return Err(invalid());
                    }
                }
                "header" | "value" | "uint32" | "uint64" | "double" => {
                    // rusty_v8 exposes the bytes only via release(), which drains
                    // the buffer but preserves object and transfer IDs. Seed the
                    // previous offset's parity for V8's two-byte string padding.
                    let prefix = bytes.len() % 2;
                    if prefix != 0 {
                        writer.write_raw_bytes(&[0]);
                    }
                    match action {
                        "header" => writer.write_header(),
                        "uint32" => writer.write_uint32(first as u32),
                        "uint64" => writer.write_uint64(
                            (u64::from(first as u32) << 32) | u64::from(second as u32),
                        ),
                        "double" => writer.write_double(first),
                        _ => {
                            if writer.write_value(context, value) != Some(true) {
                                drop(writer.release());
                                *output = None;
                                return Err(invalid());
                            }
                        }
                    };
                    let chunk = writer.release();
                    let chunk = &chunk[prefix..];
                    if chunk.len() > MAX_BYTES - bytes.len() {
                        if action == "value" {
                            *output = None;
                        }
                        return Err(invalid());
                    }
                    bytes.extend_from_slice(chunk);
                    if action == "value" {
                        return Ok(v8::Boolean::new(scope, true).into());
                    }
                }
                _ => return Err(invalid()),
            }
        }
        CloneState::Reading(reader) => match action {
            "header" => {
                if reader.read_header(context) != Some(true) {
                    return Err(invalid());
                }
                return Ok(v8::Boolean::new(scope, true).into());
            }
            "value" => return reader.read_value(context).ok_or_else(invalid),
            "uint32" => {
                let mut number = 0;
                if !reader.read_uint32(&mut number) {
                    return Err(invalid());
                }
                return Ok(v8::Integer::new_from_unsigned(scope, number).into());
            }
            "uint64" => {
                let mut number = 0;
                if !reader.read_uint64(&mut number) {
                    return Err(invalid());
                }
                let hi = v8::Integer::new_from_unsigned(scope, (number >> 32) as u32);
                let lo = v8::Integer::new_from_unsigned(scope, number as u32);
                return Ok(v8::Array::new_with_elements(scope, &[hi.into(), lo.into()]).into());
            }
            "double" => {
                let mut number = 0.0;
                if !reader.read_double(&mut number) {
                    return Err(invalid());
                }
                return Ok(v8::Number::new(scope, number).into());
            }
            "version" => {
                return Ok(
                    v8::Integer::new_from_unsigned(scope, reader.get_wire_format_version()).into(),
                );
            }
            "transfer" => {
                reader.transfer_array_buffer(first as u32, value.try_into().map_err(|_| invalid())?)
            }
            "bytes" => {
                let bytes = reader.read_raw_bytes(first as usize).ok_or_else(invalid)?;
                return byte_result(scope, bytes.to_vec());
            }
            _ => return Err(invalid()),
        },
    }
    Ok(v8::undefined(scope).into())
}

fn byte_result<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    if bytes.len() > MAX_BYTES {
        return Err(invalid());
    }
    let length = bytes.len();
    let backing = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &backing);
    v8::Uint8Array::new(scope, buffer, 0, length)
        .map(Into::into)
        .ok_or_else(invalid)
}
