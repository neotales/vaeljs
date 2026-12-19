use std::cell::{Cell, RefCell};
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use v8::{ValueDeserializerHelper as _, ValueSerializerHelper as _};

use super::NodeOpError;

const MAX_BYTES: usize = 32 * 1024 * 1024;

struct WriteView {
    buffer_prototype: Option<v8::Global<v8::Object>>,
    // Cumulative host-object (view) bytes written through this delegate
    // since the last release, so many individually-small views cannot
    // push the V8 serializer's internal buffer past the cap unnoticed.
    host_bytes: Rc<Cell<usize>>,
}

/// Reads an object's prototype inside a TryCatch so a throwing Proxy
/// prototype trap can never leave an uncleared exception behind.
fn prototype_trycatch<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
) -> Option<v8::Local<'s, v8::Value>> {
    v8::tc_scope!(let tc, scope);
    let prototype = object.get_prototype(tc);
    if tc.has_caught() {
        tc.reset();
        return None;
    }
    prototype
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
        if object.is_proxy() {
            clone_error(scope, "Unsupported host object");
            return None;
        }
        let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) else {
            clone_error(scope, "Unsupported host object");
            return None;
        };
        // NV8-15: Buffer identity follows Node's Buffer.isBuffer, which
        // accepts any prototype chain containing Buffer.prototype (not
        // only exact-prototype views). Proxy prototypes terminate the
        // walk (their traps must not run during serialization).
        let is_buffer = value.is_uint8_array()
            && self.buffer_prototype.as_ref().is_some_and(|prototype| {
                let target: v8::Local<v8::Value> = v8::Local::new(scope, prototype).into();
                let mut current = prototype_trycatch(scope, object);
                for _ in 0..16 {
                    let Some(proto) = current else { break };
                    if proto.is_proxy() {
                        break;
                    }
                    if proto == target {
                        return true;
                    }
                    let Some(parent) = v8::Local::<v8::Object>::try_from(proto).ok() else {
                        break;
                    };
                    current = prototype_trycatch(scope, parent);
                }
                false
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
        // Cumulative host-object accounting: this pinned rusty_v8 build
        // exposes no ValueSerializer delegate reallocation hook, so the
        // 32 MiB cap is enforced here (and by the deep preflight in the
        // value op) before V8 grows its internal buffer without bound.
        let host_total = self
            .host_bytes
            .get()
            .saturating_add(view.byte_length())
            .saturating_add(16);
        self.host_bytes.set(host_total);
        if host_total > MAX_BYTES {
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
        // NV8-09: move the owned Vec into the backing store (one copy
        // from the reader slice) instead of copying into a boxed slice.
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
        // Bytes already flushed out of the V8 serializer. Field writes
        // (header/uint/double/raw bytes) accumulate inside the V8
        // serializer (NV8-06) and are flushed only by value writes and
        // release, which bounds the per-op JS<->native round trips.
        output: Vec<u8>,
        // Bytes accumulated inside `writer` since the last flush, for
        // known-size ops (header=2, uint32=4, uint64/double=8, raw=len).
        pending: usize,
        // True while the not-yet-released logical stream began with
        // writeHeader at offset 0 (NV8-10 wire-version downgrade slot).
        header_at_start: bool,
        // R2 reviewer #3: a failed writeValue may have recorded object
        // ids in the V8 writer's reference table whose definitions were
        // discarded with the partial bytes. Retaining that writer would
        // silently emit corrupt back-references, so the serializer is
        // poisoned and every later op fails instead.
        poisoned: bool,
        host_bytes: Rc<Cell<usize>>,
        // R3 H4: plain `Serializer` (not `DefaultSerializer`) serializes
        // a view's FULL backing buffer, so the deep preflight must
        // charge backing byte length for views when this is false.
        default_views: bool,
        // R4 H2b: boot-captured `BigInt.prototype.valueOf` used by the
        // deep preflight to charge boxed-BigInt payloads.
        bigint_value_of: Option<v8::Global<v8::Function>>,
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

/// NV8-18: malformed clone data is a plain `Error` (matching Node), not
/// a RangeError. RangeError is reserved for genuine size violations.
fn invalid() -> NodeOpError {
    NodeOpError::new("Error", None, "Invalid or oversized serialization data")
}

fn oversized() -> NodeOpError {
    NodeOpError::range_err(
        Some("ERR_OUT_OF_RANGE"),
        "Serialized value exceeds the 32 MiB limit",
    )
}

/// R2 reviewer #3: after a failed `writeValue()` the V8 writer's
/// reference table may hold ids for discarded definitions; reusing it
/// would silently corrupt later output, so the serializer is poisoned.
fn poisoned_error() -> NodeOpError {
    NodeOpError::new(
        "Error",
        None,
        "Serializer is unusable after a failed writeValue()",
    )
}

fn deserialize_error(message: &'static str) -> NodeOpError {
    NodeOpError::new("Error", None, message)
}

fn invalid_arg_type(message: &'static str) -> NodeOpError {
    NodeOpError::new("TypeError", Some("ERR_INVALID_ARG_TYPE"), message)
}

fn make_writer(
    scope: &mut v8::PinScope<'_, '_>,
    buffer_prototype: &Option<v8::Global<v8::Object>>,
    default_views: bool,
) -> (v8::ValueSerializer<'static>, Rc<Cell<usize>>) {
    let host_bytes = Rc::new(Cell::new(0usize));
    let delegate = WriteView {
        buffer_prototype: default_views
            .then(|| {
                buffer_prototype
                    .as_ref()
                    .map(|global| v8::Global::new(scope, v8::Local::new(scope, global)))
            })
            .flatten(),
        host_bytes: Rc::clone(&host_bytes),
    };
    let writer = v8::ValueSerializer::new(scope, Box::new(delegate));
    writer.set_treat_array_buffer_views_as_host_objects(default_views);
    (writer, host_bytes)
}

/// NV8-08: cheap top-level preflight. Returns true only when the value
/// provably exceeds the 32 MiB cap regardless of encoding details, so
/// V8 never allocates a full serialized form that will be rejected.
fn preflight_oversize(value: v8::Local<'_, v8::Value>) -> bool {
    if let Ok(string) = v8::Local::<v8::String>::try_from(value) {
        // One serialized byte per code unit minimum (plus overhead).
        return string.length() > MAX_BYTES;
    }
    if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
        return buffer.byte_length() > MAX_BYTES;
    }
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
        return view.byte_length() > MAX_BYTES;
    }
    if let Ok(array) = v8::Local::<v8::Array>::try_from(value) {
        return array.length() as usize > MAX_BYTES;
    }
    if let Ok(map) = v8::Local::<v8::Map>::try_from(value) {
        return map.size() > MAX_BYTES;
    }
    if let Ok(set) = v8::Local::<v8::Set>::try_from(value) {
        return set.size() > MAX_BYTES;
    }
    false
}

/// R3 H4: own DATA descriptor value for `key`, without invoking any
/// getter. `Some(None)` = absent or accessor (never invoked);
/// `None` = the walk itself failed and cannot prove the bound.
fn own_data_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key_name: &str,
) -> Option<Option<v8::Local<'s, v8::Value>>> {
    v8::tc_scope!(let tc, scope);
    let key = v8::String::new(tc, key_name)?;
    let Some(descriptor) = object.get_own_property_descriptor(tc, key.into()) else {
        return if tc.has_caught() {
            tc.reset();
            None
        } else {
            Some(None)
        };
    };
    let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor) else {
        return Some(None);
    };
    let value_key = v8::String::new(tc, "value")?;
    if descriptor.has_own_property(tc, value_key.into()) != Some(true) {
        return Some(None);
    }
    let child = descriptor.get(tc, value_key.into());
    if tc.has_caught() {
        tc.reset();
        return None;
    }
    Some(child)
}

/// Data-valued own properties of `object`, plus a count of enumerable
/// accessor properties. Accessor getters are NEVER invoked here (V8's
/// `ValueSerializer` invokes each enumerable getter exactly once
/// during `write_value`, so pre-evaluating them would run user code
/// twice); instead the caller charges a bounded amount per accessor
/// (see `deep_preflight_oversize`). `None` = unprovable, fail closed.
fn data_children<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
) -> Option<(Vec<v8::Local<'s, v8::Value>>, usize, usize)> {
    let mut out = Vec::new();
    let mut accessors = 0usize;
    // R4 H2a: uncharged property keys previously let a 35 MiB key (or
    // the same 10 MiB key repeated across objects) allocate hundreds
    // of MiB in the serializer before `release()` enforced the cap.
    let mut key_bytes = 0usize;
    v8::tc_scope!(let tc, scope);
    let args = v8::GetPropertyNamesArgsBuilder::new()
        .mode(v8::KeyCollectionMode::OwnOnly)
        .property_filter(v8::PropertyFilter::ONLY_ENUMERABLE | v8::PropertyFilter::SKIP_SYMBOLS)
        .index_filter(v8::IndexFilter::IncludeIndices)
        .key_conversion(v8::KeyConversionMode::ConvertToString)
        .build();
    let names = object.get_own_property_names(tc, args)?;
    let len = names.length();
    if len > 200_000 {
        return None;
    }
    let value_key = v8::String::new(tc, "value")?;
    for index in 0..len {
        let Some(key) = names.get_index(tc, index) else {
            continue;
        };
        // `KeyConversionMode::ConvertToString` guarantees string keys;
        // anything else is unprovable, so fail closed.
        let Ok(key_str) = v8::Local::<v8::String>::try_from(key) else {
            return None;
        };
        key_bytes = key_bytes.saturating_add(key_str.utf8_length(tc));
        if key_bytes > MAX_BYTES {
            return None;
        }
        let key_name: v8::Local<'s, v8::Name> = key_str.into();
        let Some(descriptor) = object.get_own_property_descriptor(tc, key_name) else {
            continue;
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor) else {
            continue;
        };
        if descriptor.has_own_property(tc, value_key.into()) != Some(true) {
            accessors = accessors.saturating_add(1);
            continue;
        }
        let Some(child) = descriptor.get(tc, value_key.into()) else {
            continue;
        };
        out.push(child);
    }
    if tc.has_caught() {
        tc.reset();
        return None;
    }
    Some((out, accessors, key_bytes))
}

/// R3 H4: deep preflight that sums distinct strings, buffers and views
/// nested inside containers, so V8 fails cleanly BEFORE allocating a
/// serialized form past the 32 MiB cap (`[new ArrayBuffer(512 MiB)]`,
/// `100 x 32 MiB` views, a non-default-serializer view over a 512 MiB
/// backing buffer, a huge `Error.cause`, ...).
///
/// FAIL CLOSED: whenever traversal cannot prove the bound — child
/// count, depth or step caps exceeded, an uninspectable container, a
/// failed descriptor walk — this returns `true` (caller rejects with
/// the oversize `RangeError`) instead of deferring to the serializer.
/// The one deliberate exception is enumerable accessors: V8's
/// `ValueSerializer` invokes each enumerable getter exactly once
/// during `write_value` (verified against Node v26), and
/// rusty_v8 158.1.0 exposes no `reallocate_buffer_memory` delegate
/// hook to meter that growth mid-write, so preflight charges a
/// bounded amount per accessor WITHOUT invoking it (invoking it here
/// would run user code twice). Getter-free graphs have zero bypass:
/// every cap breach, including `Error`/`RegExp`/`BigInt`/
/// `StringObject` payloads and `Map`/`Set` sizes checked BEFORE
/// `as_array()`, is rejected before `write_value` runs.
fn deep_preflight_oversize<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    root: v8::Local<'s, v8::Value>,
    default_views: bool,
    initial_total: usize,
    bigint_value_of: Option<&v8::Global<v8::Function>>,
) -> bool {
    const MAX_STEPS: usize = 200_000;
    const MAX_DEPTH: usize = 512;
    const MAX_CHILDREN: usize = 200_000;
    let mut total = initial_total;
    if total > MAX_BYTES {
        return true;
    }
    let mut steps = 0usize;
    // FIFO: a huge buffer at index 0 is visited before thousands of
    // later siblings, and element counts are charged before queueing.
    let mut queue: std::collections::VecDeque<(v8::Local<'s, v8::Value>, usize)> =
        std::collections::VecDeque::new();
    queue.push_back((root, 0));
    let mut seen: std::collections::HashMap<i32, Vec<v8::Local<'s, v8::Object>>> =
        std::collections::HashMap::new();
    // Charge one bounded quantum per queued child up front.
    macro_rules! charge {
        ($n:expr) => {{
            total = total.saturating_add($n);
            if total > MAX_BYTES {
                return true;
            }
        }};
    }
    while let Some((value, depth)) = queue.pop_front() {
        steps += 1;
        if steps > MAX_STEPS || depth > MAX_DEPTH {
            return true;
        }
        charge!(16);
        if let Ok(bigint) = v8::Local::<v8::BigInt>::try_from(value) {
            charge!(bigint.word_count().saturating_mul(8));
            continue;
        }
        if let Ok(string) = v8::Local::<v8::String>::try_from(value) {
            charge!(string.utf8_length(scope));
            continue;
        }
        if !value.is_object() {
            continue;
        }
        let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
            return true;
        };
        if object.is_proxy() {
            // The serializer itself rejects proxies; they cannot be
            // used to smuggle a provable payload past preflight.
            continue;
        }
        let identity = object.get_identity_hash().get();
        if let Some(bucket) = seen.get(&identity)
            && bucket.contains(&object)
        {
            continue;
        }
        seen.entry(identity).or_default().push(object);
        if value.is_big_int_object() {
            // R4 H2b: a boxed BigInt has 0 own enumerable properties,
            // so the generic walk charged only 16 bytes while V8
            // serializes the full wrapped payload. Charge it via the
            // boot-captured `BigInt.prototype.valueOf` (guest tampering
            // of `BigInt.prototype.valueOf` must not forge a small
            // result); fail closed if it is unavailable, throws, or
            // does not return a primitive BigInt. Own expandos are
            // still walked below via `data_children`.
            let Some(global_fn) = bigint_value_of else {
                return true;
            };
            let charged = {
                v8::tc_scope!(let tc, scope);
                let func = v8::Local::new(tc, global_fn);
                let receiver: v8::Local<'s, v8::Value> = object.into();
                let result = func.call(tc, receiver, &[]);
                if tc.has_caught() {
                    tc.reset();
                    None
                } else {
                    result
                        .and_then(|result| v8::Local::<v8::BigInt>::try_from(result).ok())
                        .map(|bigint| bigint.word_count().saturating_mul(8))
                }
            };
            let Some(bytes) = charged else {
                return true;
            };
            charge!(bytes);
        }
        if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
            charge!(buffer.byte_length());
            continue;
        }
        if value.is_shared_array_buffer()
            && let Ok(shared) = v8::Local::<v8::SharedArrayBuffer>::try_from(value)
        {
            charge!(shared.byte_length());
            continue;
        }
        if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
            // R3 H4: a plain Serializer serializes the view's FULL
            // backing buffer; the default serializer only the window.
            let charged = if default_views {
                view.byte_length()
            } else {
                view.buffer(scope)
                    .map_or_else(|| view.byte_length(), |buffer| buffer.byte_length())
            };
            charge!(charged);
            continue;
        }
        if value.is_date() {
            continue;
        }
        if value.is_reg_exp() {
            let Ok(regexp) = v8::Local::<v8::RegExp>::try_from(value) else {
                return true;
            };
            charge!(regexp.get_source(scope).utf8_length(scope));
            continue;
        }
        if value.is_string_object() {
            // Boxed String: charge the wrapped string length (read via
            // the object's own indexed data, never a guest getter).
            let Some((children, accessors, key_bytes)) = data_children(scope, object) else {
                return true;
            };
            if children.len() > MAX_CHILDREN {
                return true;
            }
            charge!(key_bytes);
            charge!(children.len().saturating_mul(16) + accessors.saturating_mul(16));
            // Boxed strings carry their text in an internal slot
            // (rusty_v8 158 exposes no StringObject accessor); the own
            // data `length` property bounds the payload at 3 bytes per
            // code unit, charged here without invoking any getter.
            match own_data_value(scope, object, "length") {
                Some(Some(len_value)) => {
                    if let Some(n) = len_value.to_number(scope) {
                        let units = n.value();
                        if units.is_finite() && units >= 0.0 {
                            charge!((units as usize).saturating_mul(3));
                        }
                    }
                }
                Some(None) => {}
                None => return true,
            }
            for child in children {
                queue.push_back((child, depth + 1));
            }
            continue;
        }
        if value.is_native_error() {
            // Charge message/stack/cause payloads from own DATA
            // descriptors (cause is non-enumerable, so the enumerable
            // walk alone would miss a huge cause buffer entirely).
            let mut pending: Vec<v8::Local<'s, v8::Value>> = Vec::new();
            // R4 2c: `AggregateError.errors` can carry a huge payload.
            for key in ["name", "message", "stack", "cause", "errors"] {
                match own_data_value(scope, object, key) {
                    Some(Some(child)) => {
                        if let Ok(text) = v8::Local::<v8::String>::try_from(child) {
                            charge!(text.utf8_length(scope));
                        } else {
                            pending.push(child);
                        }
                    }
                    Some(None) => {}
                    None => return true,
                }
            }
            if pending.len() > MAX_CHILDREN {
                return true;
            }
            charge!(pending.len().saturating_mul(16));
            for child in pending {
                queue.push_back((child, depth + 1));
            }
            continue;
        }
        if let Ok(array) = v8::Local::<v8::Array>::try_from(value) {
            // Charge the declared length (sparse arrays stay cheap:
            // only present elements become children below), but do
            // not cap length itself — a 2M-length sparse array with
            // one element is legitimate and provably small once its
            // enumerable children are counted.
            charge!(array.length() as usize);
        }
        if value.is_map() || value.is_set() {
            // R3 H4: size() BEFORE as_array(), so a hostile/huge
            // container is rejected before materializing its entries.
            let size = if value.is_map() {
                v8::Local::<v8::Map>::try_from(value).map_or(usize::MAX, |map| map.size())
            } else {
                v8::Local::<v8::Set>::try_from(value).map_or(usize::MAX, |set| set.size())
            };
            if size > MAX_CHILDREN {
                return true;
            }
            charge!(size.saturating_mul(2));
            let entries = if value.is_map() {
                v8::Local::<v8::Map>::try_from(value)
                    .map_or_else(|_| v8::Array::new(scope, 0), |map| map.as_array(scope))
            } else {
                v8::Local::<v8::Set>::try_from(value)
                    .map_or_else(|_| v8::Array::new(scope, 0), |set| set.as_array(scope))
            };
            let len = entries.length();
            if len as usize > MAX_CHILDREN {
                return true;
            }
            charge!(len as usize);
            for index in 0..len {
                if let Some(child) = entries.get_index(scope, index) {
                    queue.push_back((child, depth + 1));
                }
            }
            continue;
        }
        let Some((children, accessors, key_bytes)) = data_children(scope, object) else {
            return true;
        };
        if children.len() > MAX_CHILDREN {
            return true;
        }
        charge!(key_bytes);
        // Charge accessor count boundedly without invoking getters.
        charge!(children.len().saturating_mul(16) + accessors.saturating_mul(16));
        for child in children {
            queue.push_back((child, depth + 1));
        }
    }
    false
}

#[op2]
#[cppgc]
pub(super) fn op_node_v8_writer(
    scope: &mut v8::PinScope<'_, '_>,
    state: &mut OpState,
    prototype: v8::Local<v8::Object>,
    default_views: bool,
) -> NativeClone {
    let buffer_prototype = default_views.then(|| v8::Global::new(scope, prototype));
    let (writer, host_bytes) = make_writer(scope, &buffer_prototype, default_views);
    // R4 H2b: clone the boot-captured intrinsic from `OpState`; fall
    // back to a fresh capture only when absent (standalone unit tests
    // that never ran `node_compat` install).
    let bigint_value_of = state
        .try_borrow::<super::V8CloneIntrinsics>()
        .and_then(|intrinsics| intrinsics.bigint_value_of.as_ref())
        .map(|global_fn| v8::Global::new(scope, v8::Local::new(scope, global_fn)))
        .or_else(|| {
            super::capture_v8_clone_intrinsics(scope)
                .bigint_value_of
                .map(|global_fn| v8::Global::new(scope, v8::Local::new(scope, &global_fn)))
        });
    NativeClone(RefCell::new(CloneState::Writing {
        writer,
        output: Vec::new(),
        pending: 0,
        header_at_start: false,
        poisoned: false,
        host_bytes,
        default_views,
        bigint_value_of,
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
        return Err(oversized());
    }
    // One owned snapshot, retained by the delegate for the reader's
    // lifetime (NV8-09): the #[buffer] slice only lends the caller's
    // bytes for this op, and the reader must not observe later mutation
    // (including of SharedArrayBuffer-backed inputs, NV8-16).
    let input: Rc<[u8]> = Rc::from(bytes);
    let delegate = ReadView {
        buffer_prototype: v8::Global::new(scope, prototype),
        _input: Rc::clone(&input),
    };
    let reader = v8::ValueDeserializer::new(scope, Box::new(delegate), &input);
    Ok(NativeClone(RefCell::new(CloneState::Reading(reader))))
}

#[allow(clippy::too_many_lines)]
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
        CloneState::Writing {
            writer,
            output,
            pending,
            header_at_start,
            poisoned,
            host_bytes,
            default_views,
            bigint_value_of,
        } => {
            if *poisoned {
                return Err(poisoned_error());
            }
            let total = output.len() + *pending;
            match action {
                "release" => {
                    let chunk = writer.release();
                    host_bytes.set(0);
                    let mut combined = std::mem::take(output);
                    combined.extend_from_slice(&chunk);
                    *pending = 0;
                    if combined.len() > MAX_BYTES {
                        *output = combined;
                        return Err(oversized());
                    }
                    // NV8-10: the embedded V8 writes wire format 16 while
                    // Node v26 reads 15. The encodings are byte-identical
                    // after the two-byte header for the common tag set
                    // (verified against Node), so downgrade the version
                    // byte of a stream that began with writeHeader at
                    // offset 0. Our own deserializer accepts both.
                    if *header_at_start
                        && combined.len() >= 2
                        && combined[0] == 0xff
                        && combined[1] == 0x10
                    {
                        combined[1] = 0x0f;
                    }
                    *header_at_start = false;
                    return byte_result(scope, combined);
                }
                "transfer" => {
                    // NV8-16: Serializer.transferArrayBuffer accepts only
                    // a real (non-shared) ArrayBuffer, matching Node.
                    if value.is_shared_array_buffer() || !value.is_array_buffer() {
                        return Err(invalid_arg_type("arrayBuffer must be an ArrayBuffer"));
                    }
                    writer.transfer_array_buffer(
                        first as u32,
                        value
                            .try_into()
                            .map_err(|_| invalid_arg_type("arrayBuffer must be an ArrayBuffer"))?,
                    );
                }
                "bytes" => {
                    let view = v8::Local::<v8::ArrayBufferView>::try_from(value).map_err(|_| {
                        invalid_arg_type("buffer must be a TypedArray or a DataView")
                    })?;
                    let len = view.byte_length();
                    if total.checked_add(len).is_none_or(|end| end > MAX_BYTES) {
                        return Err(oversized());
                    }
                    let mut tmp = vec![0; len];
                    if view.copy_contents(&mut tmp) != len {
                        return Err(deserialize_error("Cannot serialize a detached view"));
                    }
                    writer.write_raw_bytes(&tmp);
                    *pending += len;
                }
                "header" => {
                    if output.is_empty() && *pending == 0 {
                        *header_at_start = true;
                    }
                    if total + 2 > MAX_BYTES {
                        return Err(oversized());
                    }
                    writer.write_header();
                    *pending += 2;
                }
                "uint32" => {
                    // V8 encodes these as LEB128 varints, not fixed-width.
                    let encoded = leb128_len(u64::from(first as u32));
                    if total + encoded > MAX_BYTES {
                        return Err(oversized());
                    }
                    writer.write_uint32(first as u32);
                    *pending += encoded;
                }
                "uint64" => {
                    let combined = (u64::from(first as u32) << 32) | u64::from(second as u32);
                    let encoded = leb128_len(combined);
                    if total + encoded > MAX_BYTES {
                        return Err(oversized());
                    }
                    writer.write_uint64(combined);
                    *pending += encoded;
                }
                "double" => {
                    if total + 8 > MAX_BYTES {
                        return Err(oversized());
                    }
                    writer.write_double(first);
                    *pending += 8;
                }
                "value" => {
                    // R3 H4: seed the preflight with bytes already
                    // written to this stream and the serializer mode,
                    // so repeated small writes cannot accumulate past
                    // the cap and full-backing-buffer views are charged.
                    if preflight_oversize(value)
                        || deep_preflight_oversize(
                            scope,
                            value,
                            *default_views,
                            total,
                            bigint_value_of.as_ref(),
                        )
                    {
                        return Err(oversized());
                    }
                    // Flush pending field bytes first so a failed value
                    // write discards only its own partial output and the
                    // serializer stays usable (NV8-19).
                    let flushed = writer.release();
                    if output.len() + flushed.len() > MAX_BYTES {
                        *pending = 0;
                        return Err(oversized());
                    }
                    output.extend_from_slice(&flushed);
                    *pending = 0;
                    // Preserve two-byte string alignment parity across
                    // the flush boundary (previous behavior).
                    let prefix = output.len() % 2;
                    if prefix != 0 {
                        writer.write_raw_bytes(&[0]);
                    }
                    let mut write_failed = false;
                    let mut message = "Value could not be cloned.".to_owned();
                    {
                        let catch_storage = std::pin::pin!(v8::TryCatch::new(scope));
                        let mut try_catch = catch_storage.init();
                        if writer.write_value(context, value) != Some(true) {
                            write_failed = true;
                            // Extract V8's clone-error message ("... could
                            // not be cloned.") before discarding the writer.
                            if try_catch.has_caught()
                                && let Some(exception) = try_catch.exception()
                                && let Some(text) = exception.to_string(&try_catch)
                            {
                                let lossy = text.to_rust_string_lossy(&try_catch);
                                message = match lossy.strip_prefix("Error: ") {
                                    Some(rest) => rest.to_owned(),
                                    None => lossy,
                                };
                            }
                            try_catch.reset();
                        }
                    }
                    if write_failed {
                        // R2 reviewer #3: the failed value may have
                        // recorded object ids in the V8 writer's table
                        // whose definitions were just discarded. Keeping
                        // the writer alive would silently corrupt later
                        // back-references (verified against Node v26,
                        // which exhibits exactly that corruption), so the
                        // serializer is poisoned instead: every later op,
                        // including releaseBuffer, fails cleanly.
                        *poisoned = true;
                        drop(writer.release());
                        *pending = 0;
                        return Err(NodeOpError::new("Error", None, message));
                    }
                    let chunk = writer.release();
                    let chunk = &chunk[prefix..];
                    if output.len() + chunk.len() > MAX_BYTES {
                        *poisoned = true;
                        *pending = 0;
                        return Err(oversized());
                    }
                    output.extend_from_slice(chunk);
                    *pending = 0;
                    return Ok(v8::Boolean::new(scope, true).into());
                }
                _ => return Err(invalid()),
            }
        }
        CloneState::Reading(reader) => match action {
            "header" => {
                if reader.read_header(context) != Some(true) {
                    return Err(deserialize_error(
                        "Unable to deserialize cloned data due to invalid or unsupported version.",
                    ));
                }
                return Ok(v8::Boolean::new(scope, true).into());
            }
            "value" => {
                return reader
                    .read_value(context)
                    .ok_or_else(|| deserialize_error("Unable to deserialize cloned data."));
            }
            "uint32" => {
                let mut number = 0;
                if !reader.read_uint32(&mut number) {
                    return Err(deserialize_error("ReadUint32() failed"));
                }
                return Ok(v8::Integer::new_from_unsigned(scope, number).into());
            }
            "uint64" => {
                let mut number = 0;
                if !reader.read_uint64(&mut number) {
                    return Err(deserialize_error("ReadUint64() failed"));
                }
                let hi = v8::Integer::new_from_unsigned(scope, (number >> 32) as u32);
                let lo = v8::Integer::new_from_unsigned(scope, number as u32);
                return Ok(v8::Array::new_with_elements(scope, &[hi.into(), lo.into()]).into());
            }
            "double" => {
                let mut number = 0.0;
                if !reader.read_double(&mut number) {
                    return Err(deserialize_error("ReadDouble() failed"));
                }
                return Ok(v8::Number::new(scope, number).into());
            }
            "version" => {
                return Ok(
                    v8::Integer::new_from_unsigned(scope, reader.get_wire_format_version()).into(),
                );
            }
            "transfer" => {
                // NV8-16: Deserializer.transferArrayBuffer accepts an
                // ArrayBuffer or a SharedArrayBuffer, matching Node. The
                // safe transfer_shared_array_buffer helper avoids any
                // unchecked cast of the SharedArrayBuffer handle.
                if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
                    reader.transfer_array_buffer(first as u32, buffer);
                } else if value.is_shared_array_buffer()
                    && let Ok(shared) = v8::Local::<v8::SharedArrayBuffer>::try_from(value)
                {
                    reader.transfer_shared_array_buffer(first as u32, shared);
                } else {
                    return Err(invalid_arg_type(
                        "arrayBuffer must be an ArrayBuffer or SharedArrayBuffer",
                    ));
                }
            }
            "bytes" => {
                let bytes = reader
                    .read_raw_bytes(first as usize)
                    .ok_or_else(|| deserialize_error("ReadRawBytes() failed"))?;
                return byte_result(scope, bytes.to_vec());
            }
            _ => return Err(invalid()),
        },
    }
    Ok(v8::undefined(scope).into())
}

/// Byte length of V8's LEB128 varint encoding for `value`.
fn leb128_len(mut value: u64) -> usize {
    let mut length = 1;
    while value >= 0x80 {
        value >>= 7;
        length += 1;
    }
    length
}

fn byte_result<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    if bytes.len() > MAX_BYTES {
        return Err(oversized());
    }
    let length = bytes.len();
    let backing = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &backing);
    v8::Uint8Array::new(scope, buffer, 0, length)
        .map(Into::into)
        .ok_or_else(invalid)
}
