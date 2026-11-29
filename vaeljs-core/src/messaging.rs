//! V8/`deno_core` host ops and JS bindings for `vael:redis`, `vael:nats`, and `vael:amqp`.
//!
//! All pure-Rust wire protocol codecs, TLS verification (`rustls` + `webpki-roots`),
//! `Zeroizing` credential buffers, and error redaction live in [`vaeljs_messaging_core`].
//! This module enforces strict own-data-property JS option validation (rejecting
//! getters, Proxies, unknown keys, `NaN`/`Infinity`/negative numbers, and
//! `SharedArrayBuffer`-backed `Uint8Array`s) and caps open handles per isolate.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use deno_core::FromV8;
use deno_core::OpState;
use deno_core::Resource;
use deno_core::ResourceId;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use vaeljs_messaging_core::{MAX_FRAME_BYTES, MAX_HOST_BYTES, MessagingError, Zeroizing};

#[cfg(feature = "vael-redis")]
use vaeljs_messaging_core::redis::{
    DEFAULT_COMMAND_TIMEOUT_MS as REDIS_DEFAULT_COMMAND_TIMEOUT_MS,
    DEFAULT_CONNECT_TIMEOUT_MS as REDIS_DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_POOL_CONNECTIONS,
    DEFAULT_REDIS_PORT, MAX_COLLECTION_LEN, MAX_POOL_CONNECTIONS,
    MAX_TIMEOUT_MS as REDIS_MAX_TIMEOUT_MS, PubSubMessage, RedisClient, RedisConfig, RedisProtocol,
    RedisSubscription, RespValue, sanitize_redis_error,
};

#[cfg(feature = "vael-nats")]
use vaeljs_messaging_core::nats::{
    DEFAULT_CONNECT_TIMEOUT_MS as NATS_DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_NATS_PORT,
    DEFAULT_REQUEST_TIMEOUT_MS as NATS_DEFAULT_REQUEST_TIMEOUT_MS, JetStreamPubAck,
    MAX_TIMEOUT_MS as NATS_MAX_TIMEOUT_MS, NatsClient, NatsConfig, NatsMessage,
    NatsSubscribeOptions, NatsSubscription,
};

#[cfg(feature = "vael-amqp")]
use vaeljs_messaging_core::amqp::{
    AmqpChannel, AmqpConfig, AmqpConnection, AmqpConsumer, AmqpDelivery, AmqpFieldValue,
    BasicProperties, ConsumeOptions, DEFAULT_AMQP_PORT, DEFAULT_AMQPS_PORT,
    DEFAULT_COMMAND_TIMEOUT_MS as AMQP_DEFAULT_COMMAND_TIMEOUT_MS,
    DEFAULT_CONNECT_TIMEOUT_MS as AMQP_DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_FRAME_MAX,
    DEFAULT_HEARTBEAT_SECS, ExchangeDeclareOptions, MAX_FIELD_TABLE_DEPTH, MAX_FRAME_MAX,
    MAX_TIMEOUT_MS as AMQP_MAX_TIMEOUT_MS, MIN_FRAME_MAX, QueueDeclareOk, QueueDeclareOptions,
};

const MAX_SAFE_INTEGER_I64: i64 = 9_007_199_254_740_991;
#[allow(dead_code)]
const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

#[allow(dead_code)]
const MAX_OPEN_REDIS_CLIENTS: usize = 32;
#[allow(dead_code)]
const MAX_OPEN_REDIS_SUBS: usize = 128;
#[allow(dead_code)]
const MAX_OPEN_NATS_CLIENTS: usize = 32;
#[allow(dead_code)]
const MAX_OPEN_NATS_SUBS: usize = 256;
#[allow(dead_code)]
const MAX_OPEN_AMQP_CONNS: usize = 32;
#[allow(dead_code)]
const MAX_OPEN_AMQP_CHANNELS: usize = 256;

#[derive(Default)]
struct MessagingCounts {
    #[cfg(feature = "vael-redis")]
    redis_clients: AtomicUsize,
    #[cfg(feature = "vael-redis")]
    redis_subs: AtomicUsize,
    #[cfg(feature = "vael-nats")]
    nats_clients: AtomicUsize,
    #[cfg(feature = "vael-nats")]
    nats_subs: AtomicUsize,
    #[cfg(feature = "vael-amqp")]
    amqp_conns: AtomicUsize,
    #[cfg(feature = "vael-amqp")]
    amqp_channels: AtomicUsize,
}

#[derive(Clone, Default)]
struct MessagingState {
    counts: Arc<MessagingCounts>,
}

fn get_counts(state: &Rc<RefCell<OpState>>) -> Arc<MessagingCounts> {
    let mut st = state.borrow_mut();
    if !st.has::<MessagingState>() {
        st.put(MessagingState::default());
    }
    st.borrow::<MessagingState>().counts.clone()
}

#[allow(dead_code)]
fn try_reserve_handle(counter: &AtomicUsize, cap: usize) -> bool {
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= cap {
            return false;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(next) => cur = next,
        }
    }
}

#[derive(Clone, Debug)]
enum BindingFailure {
    Type(&'static str),
    Range(&'static str),
    Core { code: String, message: String },
}

impl BindingFailure {
    fn from_core(prefix: &str, err: MessagingError) -> Self {
        Self::Core {
            code: format!("{prefix}_{}", err.kind().as_suffix()),
            message: err.to_string(),
        }
    }

    fn core_static(prefix: &str, suffix: &str, message: &str) -> Self {
        Self::Core {
            code: format!("{prefix}_{suffix}"),
            message: message.to_owned(),
        }
    }
}

fn ensure_tokio_runtime(prefix: &'static str) -> Result<(), BindingFailure> {
    if tokio::runtime::Handle::try_current().is_err() {
        return Err(BindingFailure::core_static(
            prefix,
            "IO",
            "async messaging operation requires an active Tokio runtime",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared V8 helpers (strict own-data-property validation)
// ---------------------------------------------------------------------------

fn response<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let null = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, null.into(), &[], &[])
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    if let Some(key) = v8::String::new(scope, name) {
        object.create_data_property(scope, key.into(), value);
    }
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error_name: &'static str,
    err: BindingFailure,
) {
    set(scope, object, "ok", v8::Boolean::new(scope, false).into());
    match err {
        BindingFailure::Type(msg) => {
            if let Some(n) = v8::String::new(scope, "TypeError") {
                set(scope, object, "name", n.into());
            }
            if let Some(m) = v8::String::new(scope, msg) {
                set(scope, object, "message", m.into());
            }
        }
        BindingFailure::Range(msg) => {
            if let Some(n) = v8::String::new(scope, "RangeError") {
                set(scope, object, "name", n.into());
            }
            if let Some(m) = v8::String::new(scope, msg) {
                set(scope, object, "message", m.into());
            }
        }
        BindingFailure::Core { code, message } => {
            if let Some(n) = v8::String::new(scope, error_name) {
                set(scope, object, "name", n.into());
            }
            if let Some(c) = v8::String::new(scope, &code) {
                set(scope, object, "code", c.into());
            }
            if let Some(m) = v8::String::new(scope, &message) {
                set(scope, object, "message", m.into());
            }
        }
    }
}

fn copy_v8_string(
    scope: &v8::PinScope<'_, '_>,
    string: v8::Local<'_, v8::String>,
    max: usize,
) -> Result<String, BindingFailure> {
    let length = string.utf8_length(scope);
    if length > max {
        return Err(BindingFailure::Range("string exceeds maximum length"));
    }
    let capacity = length
        .checked_add(4)
        .ok_or(BindingFailure::Range("string length overflow"))?;
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| BindingFailure::Range("string allocation failed"))?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    if written > max {
        return Err(BindingFailure::Range("string exceeds maximum length"));
    }
    buffer.truncate(written);
    String::from_utf8(buffer)
        .map_err(|_| BindingFailure::Type("string contains an unpaired UTF-16 surrogate"))
}

fn copy_v8_secret_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Zeroizing<String>, BindingFailure> {
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(BindingFailure::Type("credential option must be a string"));
    };
    let length = string.utf8_length(scope);
    if length > max {
        return Err(BindingFailure::Range("credential exceeds maximum length"));
    }
    let capacity = length
        .checked_add(4)
        .ok_or(BindingFailure::Range("credential length overflow"))?;
    let mut buffer = Zeroizing::new(Vec::new());
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| BindingFailure::Range("credential allocation failed"))?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    if written > max {
        return Err(BindingFailure::Range("credential exceeds maximum length"));
    }
    buffer.truncate(written);
    let text = std::str::from_utf8(&buffer)
        .map_err(|_| BindingFailure::Type("credential contains an unpaired UTF-16 surrogate"))?;
    Ok(Zeroizing::new(text.to_owned()))
}

fn required_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
    msg: &'static str,
) -> Result<String, BindingFailure> {
    let Ok(s) = v8::Local::<v8::String>::try_from(value) else {
        return Err(BindingFailure::Type(msg));
    };
    copy_v8_string(scope, s, max)
}

#[cfg(any(feature = "vael-nats", feature = "vael-amqp"))]
struct BoundedString<const MAX: usize>(Result<String, BindingFailure>);

#[cfg(any(feature = "vael-nats", feature = "vael-amqp"))]
impl<'a, const MAX: usize> FromV8<'a> for BoundedString<MAX> {
    type Error = JsErrorBox;
    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(required_string(
            scope,
            value,
            MAX,
            "argument must be a string",
        )))
    }
}

fn optional_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
    msg: &'static str,
) -> Result<Option<String>, BindingFailure> {
    if value.is_undefined() {
        return Ok(None);
    }
    Ok(Some(required_string(scope, value, max, msg)?))
}

fn require_bool(
    value: v8::Local<'_, v8::Value>,
    msg: &'static str,
) -> Result<bool, BindingFailure> {
    let Ok(flag) = v8::Local::<v8::Boolean>::try_from(value) else {
        return Err(BindingFailure::Type(msg));
    };
    Ok(flag.is_true())
}

fn require_u64_in_range(
    value: v8::Local<'_, v8::Value>,
    min: u64,
    max: u64,
    type_msg: &'static str,
    range_msg: &'static str,
) -> Result<u64, BindingFailure> {
    let Ok(number) = v8::Local::<v8::Number>::try_from(value) else {
        return Err(BindingFailure::Type(type_msg));
    };
    let v = number.value();
    if !v.is_finite() || v.fract() != 0.0 {
        return Err(BindingFailure::Range(range_msg));
    }
    if v < min as f64 || v > max as f64 {
        return Err(BindingFailure::Range(range_msg));
    }
    Ok(v as u64)
}

#[cfg(feature = "vael-redis")]
fn require_i64(value: v8::Local<'_, v8::Value>, msg: &'static str) -> Result<i64, BindingFailure> {
    let Ok(number) = v8::Local::<v8::Number>::try_from(value) else {
        return Err(BindingFailure::Type(msg));
    };
    let v = number.value();
    if !v.is_finite() || v.fract() != 0.0 || v < -MAX_SAFE_INTEGER_F64 || v > MAX_SAFE_INTEGER_F64 {
        return Err(BindingFailure::Range(
            "integer must be a finite safe integer",
        ));
    }
    Ok(v as i64)
}

#[cfg(feature = "vael-amqp")]
fn require_u64_tag(value: v8::Local<'_, v8::Value>) -> Result<u64, BindingFailure> {
    if let Ok(bi) = v8::Local::<v8::BigInt>::try_from(value) {
        let (v, ok) = bi.u64_value();
        if !ok {
            return Err(BindingFailure::Range(
                "deliveryTag must be a non-negative u64",
            ));
        }
        return Ok(v);
    }
    require_u64_in_range(
        value,
        0,
        MAX_SAFE_INTEGER_I64 as u64,
        "deliveryTag must be an integer or BigInt",
        "deliveryTag must be a non-negative safe integer",
    )
}

fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Vec<u8>, BindingFailure> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(BindingFailure::Type("expected a Uint8Array"));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(BindingFailure::Type("Uint8Array buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(BindingFailure::Type("Uint8Array buffer is detached"));
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(BindingFailure::Type(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if store.is_resizable_by_user_javascript() {
        return Err(BindingFailure::Type(
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    let length = view.byte_length();
    if length > max {
        return Err(BindingFailure::Range(
            "Uint8Array payload exceeds 16 MiB limit",
        ));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| BindingFailure::Range("byte buffer allocation failed"))?;
    bytes.resize(length, 0);
    if length > 0 && view.copy_contents(&mut bytes) != length {
        return Err(BindingFailure::Type(
            "Uint8Array buffer is detached or out of bounds",
        ));
    }
    Ok(bytes)
}

#[allow(dead_code)]
fn read_payload_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Vec<u8>, BindingFailure> {
    if value.is_undefined() {
        return Ok(Vec::new());
    }
    if let Ok(s) = v8::Local::<v8::String>::try_from(value) {
        return Ok(copy_v8_string(scope, s, max)?.into_bytes());
    }
    if value.is_uint8_array() {
        return read_uint8_array(scope, value, max);
    }
    Err(BindingFailure::Type(
        "payload must be a string or Uint8Array",
    ))
}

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

#[cfg(feature = "vael-redis")]
fn bytes_to_text_or_uint8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Value>> {
    if let Ok(text) = std::str::from_utf8(&bytes) {
        return v8::String::new(scope, text).map(Into::into);
    }
    bytes_to_v8(scope, bytes).map(Into::into)
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, BindingFailure> {
    let object = v8::Object::new(scope);
    object
        .get_prototype(scope)
        .ok_or(BindingFailure::Type("expected plain object"))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, BindingFailure> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(BindingFailure::Type("invalid property descriptor key"));
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or(BindingFailure::Type("failed reading property descriptor")),
        Some(false) => Ok(None),
        None => Err(BindingFailure::Type(
            "failed inspecting property descriptor",
        )),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, BindingFailure> {
    let Some(value) = own_descriptor_field(scope, object, name)? else {
        return Err(BindingFailure::Type("missing descriptor boolean"));
    };
    if !value.is_boolean() {
        return Err(BindingFailure::Type("invalid descriptor boolean"));
    }
    Ok(value.boolean_value(scope))
}

fn parse_plain_object<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingFailure>,
) -> Result<(), BindingFailure> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(BindingFailure::Type("options must be a plain object"));
    }
    let object = v8::Local::<v8::Object>::try_from(value)
        .map_err(|_| BindingFailure::Type("options must be a plain object"))?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(BindingFailure::Type("options must be a plain object"));
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
        return Err(BindingFailure::Type("options must be a plain object"));
    }
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(BindingFailure::Type("failed reading options properties"));
    };
    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(BindingFailure::Type("failed reading option property name"));
        };
        if name_value.is_symbol() {
            return Err(BindingFailure::Type("symbol properties are not supported"));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(BindingFailure::Type("invalid option property name"));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(BindingFailure::Type("failed reading option descriptor"));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(BindingFailure::Type("invalid option descriptor"));
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err(BindingFailure::Type(
                "non-enumerable option properties are not supported",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(BindingFailure::Type(
                "accessor properties (getters/setters) are not supported",
            ));
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(BindingFailure::Type("option key must be a string"));
        };
        let key = copy_v8_string(scope, key_str, 1024)?;
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value")? else {
            return Err(BindingFailure::Type("missing option property value"));
        };
        on_field(scope, &key, field_value)?;
    }
    Ok(())
}

#[cfg(feature = "vael-nats")]
fn v8_to_json_value(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    depth: usize,
) -> Result<serde_json::Value, BindingFailure> {
    if depth > 16 {
        return Err(BindingFailure::Range(
            "configuration object exceeds maximum nesting depth",
        ));
    }
    if value.is_null() {
        return Ok(serde_json::Value::Null);
    }
    if value.is_boolean() {
        return Ok(serde_json::Value::Bool(value.boolean_value(scope)));
    }
    if let Ok(num) = v8::Local::<v8::Number>::try_from(value) {
        let v = num.value();
        if !v.is_finite() {
            return Err(BindingFailure::Range("configuration number must be finite"));
        }
        if v.fract() == 0.0 && v >= i64::MIN as f64 && v <= i64::MAX as f64 {
            return Ok(serde_json::Value::Number((v as i64).into()));
        }
        let n = serde_json::Number::from_f64(v)
            .ok_or(BindingFailure::Range("invalid configuration number"))?;
        return Ok(serde_json::Value::Number(n));
    }
    if let Ok(s) = v8::Local::<v8::String>::try_from(value) {
        return Ok(serde_json::Value::String(copy_v8_string(
            scope,
            s,
            64 * 1024,
        )?));
    }
    if value.is_array() {
        let arr = v8::Local::<v8::Array>::try_from(value)
            .map_err(|_| BindingFailure::Type("expected array"))?;
        let len = arr.length();
        if len > 4096 {
            return Err(BindingFailure::Range("array exceeds maximum length"));
        }
        let mut items = Vec::with_capacity(len as usize);
        for i in 0..len {
            let elem = arr
                .get_index(scope, i)
                .ok_or(BindingFailure::Type("failed reading array element"))?;
            items.push(v8_to_json_value(scope, elem, depth + 1)?);
        }
        return Ok(serde_json::Value::Array(items));
    }
    let mut map = serde_json::Map::new();
    parse_plain_object(scope, value, |s, k, v| {
        if !v.is_undefined() {
            map.insert(k.to_owned(), v8_to_json_value(s, v, depth + 1)?);
        }
        Ok(())
    })?;
    Ok(serde_json::Value::Object(map))
}

#[cfg(feature = "vael-nats")]
fn json_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    val: &serde_json::Value,
) -> Option<v8::Local<'s, v8::Value>> {
    match val {
        serde_json::Value::Null => Some(v8::null(scope).into()),
        serde_json::Value::Bool(b) => Some(v8::Boolean::new(scope, *b).into()),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if (-MAX_SAFE_INTEGER_I64..=MAX_SAFE_INTEGER_I64).contains(&i) {
                    return Some(v8::Number::new(scope, i as f64).into());
                }
                return Some(v8::BigInt::new_from_i64(scope, i).into());
            }
            if let Some(u) = n.as_u64() {
                if u <= MAX_SAFE_INTEGER_I64 as u64 {
                    return Some(v8::Number::new(scope, u as f64).into());
                }
                return Some(v8::BigInt::new_from_u64(scope, u).into());
            }
            n.as_f64().map(|f| v8::Number::new(scope, f).into())
        }
        serde_json::Value::String(s) => v8::String::new(scope, s).map(Into::into),
        serde_json::Value::Array(arr) => {
            let out = v8::Array::new(scope, arr.len() as i32);
            for (i, item) in arr.iter().enumerate() {
                let v = json_to_v8(scope, item)?;
                out.set_index(scope, i as u32, v);
            }
            Some(out.into())
        }
        serde_json::Value::Object(obj) => {
            let out = v8::Object::new(scope);
            for (k, v) in obj {
                let val_v8 = json_to_v8(scope, v)?;
                set(scope, out, k, val_v8);
            }
            Some(out.into())
        }
    }
}

// ===========================================================================
// Redis (`vael-redis`)
// ===========================================================================
#[cfg(feature = "vael-redis")]
mod redis_ops {
    use super::*;

    struct RedisClientResource {
        client: RedisClient,
        counts: Arc<MessagingCounts>,
    }

    impl Drop for RedisClientResource {
        fn drop(&mut self) {
            self.counts.redis_clients.fetch_sub(1, Ordering::AcqRel);
        }
    }

    impl Resource for RedisClientResource {
        fn name(&self) -> Cow<'_, str> {
            "vael::redis::Client".into()
        }
    }

    struct RedisSubResource {
        sub: Arc<RedisSubscription>,
        counts: Arc<MessagingCounts>,
    }

    impl Drop for RedisSubResource {
        fn drop(&mut self) {
            self.counts.redis_subs.fetch_sub(1, Ordering::AcqRel);
        }
    }

    impl Resource for RedisSubResource {
        fn name(&self) -> Cow<'_, str> {
            "vael::redis::Subscription".into()
        }
    }

    struct RedisConnectInput(Result<RedisConfig, BindingFailure>);

    impl<'a> FromV8<'a> for RedisConnectInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_redis_config(scope, value)))
        }
    }

    fn parse_redis_config(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<RedisConfig, BindingFailure> {
        let mut cfg = RedisConfig::default();
        let mut has_host = false;
        parse_plain_object(scope, value, |s, key, val| match key {
            "host" => {
                cfg.host = required_string(s, val, MAX_HOST_BYTES, "host must be a string")?;
                has_host = true;
                Ok(())
            }
            "port" => {
                if !val.is_undefined() {
                    cfg.port = require_u64_in_range(
                        val,
                        1,
                        65535,
                        "port must be an integer",
                        "port must be between 1 and 65535",
                    )? as u16;
                }
                Ok(())
            }
            "username" => {
                cfg.username = optional_string(s, val, 1024, "username must be a string")?;
                Ok(())
            }
            "password" => {
                if !val.is_undefined() {
                    cfg.password = Some(copy_v8_secret_string(s, val, 16 * 1024)?);
                }
                Ok(())
            }
            "db" => {
                if !val.is_undefined() {
                    cfg.db = require_u64_in_range(
                        val,
                        0,
                        65535,
                        "db must be an integer",
                        "db must be between 0 and 65535",
                    )? as u16;
                }
                Ok(())
            }
            "tls" => {
                if !val.is_undefined() {
                    cfg.tls = require_bool(val, "tls must be a boolean")?;
                }
                Ok(())
            }
            "protocol" => {
                if !val.is_undefined() {
                    let p = require_u64_in_range(
                        val,
                        2,
                        3,
                        "protocol must be 2 or 3",
                        "protocol must be 2 or 3",
                    )?;
                    cfg.protocol = Some(if p == 2 {
                        RedisProtocol::Resp2
                    } else {
                        RedisProtocol::Resp3
                    });
                }
                Ok(())
            }
            "maxConnections" => {
                if !val.is_undefined() {
                    cfg.max_connections = require_u64_in_range(
                        val,
                        1,
                        MAX_POOL_CONNECTIONS as u64,
                        "maxConnections must be an integer",
                        "maxConnections must be between 1 and 128",
                    )? as usize;
                }
                Ok(())
            }
            "connectTimeoutMs" => {
                if !val.is_undefined() {
                    cfg.connect_timeout_ms = require_u64_in_range(
                        val,
                        1,
                        REDIS_MAX_TIMEOUT_MS,
                        "connectTimeoutMs must be an integer",
                        "connectTimeoutMs must be between 1 and 300000",
                    )?;
                }
                Ok(())
            }
            "commandTimeoutMs" => {
                if !val.is_undefined() {
                    cfg.command_timeout_ms = require_u64_in_range(
                        val,
                        1,
                        REDIS_MAX_TIMEOUT_MS,
                        "commandTimeoutMs must be an integer",
                        "commandTimeoutMs must be between 1 and 300000",
                    )?;
                }
                Ok(())
            }
            _ => Err(BindingFailure::Type("unknown Redis connect option")),
        })?;
        if !has_host {
            return Err(BindingFailure::Type("Redis connect requires options.host"));
        }
        let _ = (
            REDIS_DEFAULT_CONNECT_TIMEOUT_MS,
            REDIS_DEFAULT_COMMAND_TIMEOUT_MS,
            DEFAULT_POOL_CONNECTIONS,
            DEFAULT_REDIS_PORT,
        );
        Ok(cfg)
    }

    fn parse_redis_arg(
        scope: &v8::PinScope<'_, '_>,
        val: v8::Local<'_, v8::Value>,
    ) -> Result<Vec<u8>, BindingFailure> {
        if let Ok(s) = v8::Local::<v8::String>::try_from(val) {
            return Ok(copy_v8_string(scope, s, MAX_FRAME_BYTES)?.into_bytes());
        }
        if let Ok(n) = v8::Local::<v8::Number>::try_from(val) {
            let v = n.value();
            if !v.is_finite() {
                return Err(BindingFailure::Range(
                    "Redis argument number must be finite",
                ));
            }
            if v.fract() == 0.0 && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&v) {
                return Ok((v as i64).to_string().into_bytes());
            }
            return Ok(v.to_string().into_bytes());
        }
        if let Ok(bi) = v8::Local::<v8::BigInt>::try_from(val) {
            let (i, ok) = bi.i64_value();
            if ok {
                return Ok(i.to_string().into_bytes());
            }
            let (u, ok_u) = bi.u64_value();
            if ok_u {
                return Ok(u.to_string().into_bytes());
            }
            return Err(BindingFailure::Range("BigInt argument out of 64-bit range"));
        }
        if val.is_uint8_array() {
            return read_uint8_array(scope, val, MAX_FRAME_BYTES);
        }
        Err(BindingFailure::Type(
            "Redis argument must be a string, finite number, BigInt, or Uint8Array",
        ))
    }

    struct RedisArgsInput(Result<Vec<Vec<u8>>, BindingFailure>);

    impl<'a> FromV8<'a> for RedisArgsInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_redis_args_array(scope, value)))
        }
    }

    fn parse_redis_args_array(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<Vec<Vec<u8>>, BindingFailure> {
        let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
            return Err(BindingFailure::Type("expected arguments array"));
        };
        let len = arr.length() as usize;
        if len == 0 || len > MAX_COLLECTION_LEN {
            return Err(BindingFailure::Range("invalid Redis argument count"));
        }
        let mut out = Vec::with_capacity(len.min(64));
        for i in 0..len {
            let item = arr
                .get_index(scope, i as u32)
                .ok_or(BindingFailure::Type("failed reading command argument"))?;
            out.push(parse_redis_arg(scope, item)?);
        }
        Ok(out)
    }

    struct RedisSetOptsInput(Result<Vec<Vec<u8>>, BindingFailure>);

    impl<'a> FromV8<'a> for RedisSetOptsInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_redis_set_opts(scope, value)))
        }
    }

    fn parse_redis_set_opts(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<Vec<Vec<u8>>, BindingFailure> {
        if value.is_undefined() {
            return Ok(Vec::new());
        }
        let mut ex: Option<u64> = None;
        let mut px: Option<u64> = None;
        let mut nx = false;
        let mut xx = false;
        let mut keep_ttl = false;
        let mut get = false;
        parse_plain_object(scope, value, |_s, key, val| match key {
            "ex" => {
                if !val.is_undefined() {
                    ex = Some(require_u64_in_range(
                        val,
                        1,
                        MAX_SAFE_INTEGER_I64 as u64,
                        "ex must be an integer",
                        "ex must be a positive integer",
                    )?);
                }
                Ok(())
            }
            "px" => {
                if !val.is_undefined() {
                    px = Some(require_u64_in_range(
                        val,
                        1,
                        MAX_SAFE_INTEGER_I64 as u64,
                        "px must be an integer",
                        "px must be a positive integer",
                    )?);
                }
                Ok(())
            }
            "nx" => {
                if !val.is_undefined() {
                    nx = require_bool(val, "nx must be a boolean")?;
                }
                Ok(())
            }
            "xx" => {
                if !val.is_undefined() {
                    xx = require_bool(val, "xx must be a boolean")?;
                }
                Ok(())
            }
            "keepTtl" => {
                if !val.is_undefined() {
                    keep_ttl = require_bool(val, "keepTtl must be a boolean")?;
                }
                Ok(())
            }
            "get" => {
                if !val.is_undefined() {
                    get = require_bool(val, "get must be a boolean")?;
                }
                Ok(())
            }
            _ => Err(BindingFailure::Type("unknown Redis set option")),
        })?;
        if ex.is_some() && px.is_some() {
            return Err(BindingFailure::Type("ex and px are mutually exclusive"));
        }
        if nx && xx {
            return Err(BindingFailure::Type("nx and xx are mutually exclusive"));
        }
        let mut out = Vec::new();
        if let Some(secs) = ex {
            out.push(b"EX".to_vec());
            out.push(secs.to_string().into_bytes());
        }
        if let Some(ms) = px {
            out.push(b"PX".to_vec());
            out.push(ms.to_string().into_bytes());
        }
        if nx {
            out.push(b"NX".to_vec());
        }
        if xx {
            out.push(b"XX".to_vec());
        }
        if keep_ttl {
            out.push(b"KEEPTTL".to_vec());
        }
        if get {
            out.push(b"GET".to_vec());
        }
        Ok(out)
    }

    struct RedisPipelineInput(Result<Vec<Vec<Vec<u8>>>, BindingFailure>);

    impl<'a> FromV8<'a> for RedisPipelineInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_pipeline(scope, value)))
        }
    }

    fn parse_pipeline(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<Vec<Vec<Vec<u8>>>, BindingFailure> {
        let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
            return Err(BindingFailure::Type("pipeline commands must be an array"));
        };
        let len = arr.length() as usize;
        if len > 10_000 {
            return Err(BindingFailure::Range(
                "pipeline exceeds maximum of 10000 commands",
            ));
        }
        let mut cmds = Vec::with_capacity(len.min(128));
        for i in 0..len {
            let item = arr
                .get_index(scope, i as u32)
                .ok_or(BindingFailure::Type("failed reading pipeline command"))?;
            cmds.push(parse_redis_args_array(scope, item)?);
        }
        Ok(cmds)
    }

    struct RedisChannelsInput(Result<Vec<Vec<u8>>, BindingFailure>);

    impl<'a> FromV8<'a> for RedisChannelsInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_channels(scope, value)))
        }
    }

    fn parse_channels(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<Vec<Vec<u8>>, BindingFailure> {
        if let Ok(s) = v8::Local::<v8::String>::try_from(value) {
            let text = copy_v8_string(scope, s, 16 * 1024)?;
            if text.is_empty() {
                return Err(BindingFailure::Range("channel name must not be empty"));
            }
            return Ok(vec![text.into_bytes()]);
        }
        let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
            return Err(BindingFailure::Type(
                "channels must be a string or string array",
            ));
        };
        let len = arr.length() as usize;
        if len == 0 || len > 1024 {
            return Err(BindingFailure::Range(
                "channels array must have 1 to 1024 items",
            ));
        }
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let item = arr
                .get_index(scope, i as u32)
                .ok_or(BindingFailure::Type("failed reading channel"))?;
            let ch = required_string(scope, item, 16 * 1024, "channel must be a string")?;
            if ch.is_empty() {
                return Err(BindingFailure::Range("channel name must not be empty"));
            }
            out.push(ch.into_bytes());
        }
        Ok(out)
    }

    struct RedisRangeInput(Result<(Vec<u8>, i64, i64), BindingFailure>);

    impl<'a> FromV8<'a> for RedisRangeInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected lrange args"));
                };
                let key = arr
                    .get_index(scope, 0)
                    .ok_or(BindingFailure::Type("missing key"))?;
                let start = arr
                    .get_index(scope, 1)
                    .ok_or(BindingFailure::Type("missing start"))?;
                let stop = arr
                    .get_index(scope, 2)
                    .ok_or(BindingFailure::Type("missing stop"))?;
                let k = parse_redis_arg(scope, key)?;
                let s = require_i64(start, "start must be an integer")?;
                let e = require_i64(stop, "stop must be an integer")?;
                Ok((k, s, e))
            })();
            Ok(Self(res))
        }
    }

    struct RedisExpireInput(Result<(Vec<u8>, u64), BindingFailure>);

    impl<'a> FromV8<'a> for RedisExpireInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected expire args"));
                };
                let key = arr
                    .get_index(scope, 0)
                    .ok_or(BindingFailure::Type("missing key"))?;
                let secs = arr
                    .get_index(scope, 1)
                    .ok_or(BindingFailure::Type("missing seconds"))?;
                let k = parse_redis_arg(scope, key)?;
                let s = require_u64_in_range(
                    secs,
                    0,
                    MAX_SAFE_INTEGER_I64 as u64,
                    "seconds must be an integer",
                    "seconds must be a non-negative safe integer",
                )?;
                Ok((k, s))
            })();
            Ok(Self(res))
        }
    }

    enum RedisOpOutcome {
        Id(ResourceId),
        Unit,
        Value(RespValue),
        Pipeline(Vec<RespValue>),
        HGetAll(RespValue),
        SubMessage(Option<PubSubMessage>),
        Err(BindingFailure),
    }

    fn resp_to_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: RespValue,
        error_as_value: bool,
    ) -> Option<v8::Local<'s, v8::Value>> {
        match val {
            RespValue::SimpleString(s) => v8::String::new(scope, &s).map(Into::into),
            RespValue::SimpleError(s) => {
                if !error_as_value {
                    return None;
                }
                let err = sanitize_redis_error(&s);
                let obj = response(scope);
                set(
                    scope,
                    obj,
                    "__redisError",
                    v8::Boolean::new(scope, true).into(),
                );
                let code_str = format!("VAEL_REDIS_{}", err.kind().as_suffix());
                if let Some(c) = v8::String::new(scope, &code_str) {
                    set(scope, obj, "code", c.into());
                }
                if let Some(m) = v8::String::new(scope, &err.to_string()) {
                    set(scope, obj, "message", m.into());
                }
                Some(obj.into())
            }
            RespValue::BulkError(b) => {
                if !error_as_value {
                    return None;
                }
                let err = sanitize_redis_error(&String::from_utf8_lossy(&b));
                let obj = response(scope);
                set(
                    scope,
                    obj,
                    "__redisError",
                    v8::Boolean::new(scope, true).into(),
                );
                let code_str = format!("VAEL_REDIS_{}", err.kind().as_suffix());
                if let Some(c) = v8::String::new(scope, &code_str) {
                    set(scope, obj, "code", c.into());
                }
                if let Some(m) = v8::String::new(scope, &err.to_string()) {
                    set(scope, obj, "message", m.into());
                }
                Some(obj.into())
            }
            RespValue::Integer(i) => {
                if (-MAX_SAFE_INTEGER_I64..=MAX_SAFE_INTEGER_I64).contains(&i) {
                    Some(v8::Number::new(scope, i as f64).into())
                } else {
                    Some(v8::BigInt::new_from_i64(scope, i).into())
                }
            }
            RespValue::BulkString(b) => bytes_to_text_or_uint8(scope, b),
            RespValue::VerbatimString { data, .. } => bytes_to_text_or_uint8(scope, data),
            RespValue::Null => Some(v8::null(scope).into()),
            RespValue::Boolean(b) => Some(v8::Boolean::new(scope, b).into()),
            RespValue::Double(f) => Some(v8::Number::new(scope, f).into()),
            RespValue::BigNumber(s) => v8::String::new(scope, &s).map(Into::into),
            RespValue::Array(items) | RespValue::Set(items) | RespValue::Push(items) => {
                let arr = v8::Array::new(scope, items.len() as i32);
                for (idx, item) in items.into_iter().enumerate() {
                    let v = resp_to_v8(scope, item, error_as_value)?;
                    arr.set_index(scope, idx as u32, v);
                }
                Some(arr.into())
            }
            RespValue::Map(entries) => {
                let obj = v8::Object::new(scope);
                for (k, v) in entries {
                    let key_str = match k {
                        RespValue::SimpleString(s) => s,
                        RespValue::BulkString(b) => String::from_utf8_lossy(&b).into_owned(),
                        RespValue::Integer(i) => i.to_string(),
                        _ => continue,
                    };
                    let val_v8 = resp_to_v8(scope, v, error_as_value)?;
                    set(scope, obj, &key_str, val_v8);
                }
                Some(obj.into())
            }
        }
    }

    fn resp_hgetall_to_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: RespValue,
    ) -> Option<v8::Local<'s, v8::Value>> {
        let obj = v8::Object::new(scope);
        match val {
            RespValue::Map(entries) => {
                for (k, v) in entries {
                    let key = match k {
                        RespValue::BulkString(b) => String::from_utf8_lossy(&b).into_owned(),
                        RespValue::SimpleString(s) => s,
                        _ => continue,
                    };
                    let val_v8 = resp_to_v8(scope, v, false)?;
                    set(scope, obj, &key, val_v8);
                }
                Some(obj.into())
            }
            RespValue::Array(items) => {
                let mut iter = items.into_iter();
                while let Some(k) = iter.next() {
                    let Some(v) = iter.next() else {
                        break;
                    };
                    let key = match k {
                        RespValue::BulkString(b) => String::from_utf8_lossy(&b).into_owned(),
                        RespValue::SimpleString(s) => s,
                        _ => continue,
                    };
                    let val_v8 = resp_to_v8(scope, v, false)?;
                    set(scope, obj, &key, val_v8);
                }
                Some(obj.into())
            }
            RespValue::Null => Some(obj.into()),
            _ => None,
        }
    }

    impl<'a> ToV8<'a> for RedisOpOutcome {
        type Error = JsErrorBox;

        fn to_v8<'i>(
            self,
            scope: &mut v8::PinScope<'a, 'i>,
        ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
            let object = response(scope);
            match self {
                Self::Id(rid) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(
                        scope,
                        object,
                        "id",
                        v8::Number::new(scope, f64::from(rid)).into(),
                    );
                }
                Self::Unit => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                }
                Self::Value(val) => {
                    if let Some(js_val) = resp_to_v8(scope, val, false) {
                        set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                        set(scope, object, "value", js_val);
                    } else {
                        set_failure(
                            scope,
                            object,
                            "RedisError",
                            BindingFailure::core_static(
                                "VAEL_REDIS",
                                "PROTOCOL",
                                "invalid RESP reply",
                            ),
                        );
                    }
                }
                Self::Pipeline(vals) => {
                    let arr = v8::Array::new(scope, vals.len() as i32);
                    for (idx, val) in vals.into_iter().enumerate() {
                        if let Some(js_val) = resp_to_v8(scope, val, true) {
                            arr.set_index(scope, idx as u32, js_val);
                        }
                    }
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", arr.into());
                }
                Self::HGetAll(val) => {
                    if let Some(js_val) = resp_hgetall_to_v8(scope, val) {
                        set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                        set(scope, object, "value", js_val);
                    } else {
                        set_failure(
                            scope,
                            object,
                            "RedisError",
                            BindingFailure::core_static(
                                "VAEL_REDIS",
                                "PROTOCOL",
                                "unexpected HGETALL response",
                            ),
                        );
                    }
                }
                Self::SubMessage(opt) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    match opt {
                        Some(msg) => {
                            set(scope, object, "done", v8::Boolean::new(scope, false).into());
                            if let Some(ch) = bytes_to_text_or_uint8(scope, msg.channel) {
                                set(scope, object, "channel", ch);
                            }
                            if let Some(payload) = bytes_to_text_or_uint8(scope, msg.message) {
                                set(scope, object, "message", payload);
                            }
                        }
                        None => {
                            set(scope, object, "done", v8::Boolean::new(scope, true).into());
                        }
                    }
                }
                Self::Err(err) => {
                    set_failure(scope, object, "RedisError", err);
                }
            }
            Ok(object.into())
        }
    }

    fn get_redis_client(
        state: &Rc<RefCell<OpState>>,
        rid: ResourceId,
    ) -> Result<RedisClient, BindingFailure> {
        state
            .borrow()
            .resource_table
            .get::<RedisClientResource>(rid)
            .map(|r| r.client.clone())
            .map_err(|_| {
                BindingFailure::core_static("VAEL_REDIS", "CLOSED", "Redis client is closed")
            })
    }

    #[op2]
    async fn op_vael_redis_connect(
        state: Rc<RefCell<OpState>>,
        #[scoped] config: RedisConnectInput,
    ) -> RedisOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_REDIS") {
            return RedisOpOutcome::Err(e);
        }
        let cfg = match config.0 {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let counts = get_counts(&state);
        if !try_reserve_handle(&counts.redis_clients, MAX_OPEN_REDIS_CLIENTS) {
            return RedisOpOutcome::Err(BindingFailure::core_static(
                "VAEL_REDIS",
                "LIMIT",
                "maximum open Redis clients per isolate reached",
            ));
        }
        match RedisClient::connect(cfg).await {
            Ok(client) => {
                let rid = state
                    .borrow_mut()
                    .resource_table
                    .add(RedisClientResource { client, counts });
                RedisOpOutcome::Id(rid)
            }
            Err(err) => {
                counts.redis_clients.fetch_sub(1, Ordering::AcqRel);
                RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", err))
            }
        }
    }

    #[op2]
    async fn op_vael_redis_command(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] args: RedisArgsInput,
    ) -> RedisOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_REDIS") {
            return RedisOpOutcome::Err(e);
        }
        let args = match args.0 {
            Ok(a) => a,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let client = match get_redis_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        match client.command(&args).await {
            Ok(val) => RedisOpOutcome::Value(val),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_set_with_opts(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] args: RedisArgsInput,
        #[scoped] opts: RedisSetOptsInput,
    ) -> RedisOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_REDIS") {
            return RedisOpOutcome::Err(e);
        }
        let mut full_args = match args.0 {
            Ok(a) => a,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let extra = match opts.0 {
            Ok(o) => o,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        full_args.extend(extra);
        let client = match get_redis_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        match client.command(&full_args).await {
            Ok(val) => RedisOpOutcome::Value(val),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_hgetall(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] args: RedisArgsInput,
    ) -> RedisOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_REDIS") {
            return RedisOpOutcome::Err(e);
        }
        let args = match args.0 {
            Ok(a) => a,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let client = match get_redis_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        match client.command(&args).await {
            Ok(val) => RedisOpOutcome::HGetAll(val),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_lrange(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] input: RedisRangeInput,
    ) -> RedisOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_REDIS") {
            return RedisOpOutcome::Err(e);
        }
        let (key, start, stop) = match input.0 {
            Ok(v) => v,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let client = match get_redis_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let args = vec![
            b"LRANGE".to_vec(),
            key,
            start.to_string().into_bytes(),
            stop.to_string().into_bytes(),
        ];
        match client.command(&args).await {
            Ok(val) => RedisOpOutcome::Value(val),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_expire(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] input: RedisExpireInput,
    ) -> RedisOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_REDIS") {
            return RedisOpOutcome::Err(e);
        }
        let (key, secs) = match input.0 {
            Ok(v) => v,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let client = match get_redis_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let args = vec![b"EXPIRE".to_vec(), key, secs.to_string().into_bytes()];
        match client.command(&args).await {
            Ok(val) => RedisOpOutcome::Value(val),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_pipeline(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] cmds: RedisPipelineInput,
    ) -> RedisOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_REDIS") {
            return RedisOpOutcome::Err(e);
        }
        let cmds = match cmds.0 {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let client = match get_redis_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        match client.pipeline(&cmds).await {
            Ok(vals) => RedisOpOutcome::Pipeline(vals),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_subscribe(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] channels: RedisChannelsInput,
    ) -> RedisOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_REDIS") {
            return RedisOpOutcome::Err(e);
        }
        let channels = match channels.0 {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let client = match get_redis_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let counts = get_counts(&state);
        if !try_reserve_handle(&counts.redis_subs, MAX_OPEN_REDIS_SUBS) {
            return RedisOpOutcome::Err(BindingFailure::core_static(
                "VAEL_REDIS",
                "LIMIT",
                "maximum open Redis subscriptions per isolate reached",
            ));
        }
        match client.subscribe(channels).await {
            Ok(sub) => {
                let sub_rid = state.borrow_mut().resource_table.add(RedisSubResource {
                    sub: Arc::new(sub),
                    counts,
                });
                RedisOpOutcome::Id(sub_rid)
            }
            Err(e) => {
                counts.redis_subs.fetch_sub(1, Ordering::AcqRel);
                RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e))
            }
        }
    }

    #[op2]
    async fn op_vael_redis_sub_next(
        state: Rc<RefCell<OpState>>,
        #[smi] sub_rid: ResourceId,
    ) -> RedisOpOutcome {
        let sub = match state
            .borrow()
            .resource_table
            .get::<RedisSubResource>(sub_rid)
        {
            Ok(r) => r.sub.clone(),
            Err(_) => return RedisOpOutcome::SubMessage(None),
        };
        RedisOpOutcome::SubMessage(sub.next().await)
    }

    #[op2]
    async fn op_vael_redis_sub_unsubscribe(
        state: Rc<RefCell<OpState>>,
        #[smi] sub_rid: ResourceId,
        #[scoped] channels: RedisArgsInput,
    ) -> RedisOpOutcome {
        let ch = channels.0.unwrap_or_default();
        let sub = match state
            .borrow()
            .resource_table
            .get::<RedisSubResource>(sub_rid)
        {
            Ok(r) => r.sub.clone(),
            Err(_) => return RedisOpOutcome::Unit,
        };
        let _ = sub.unsubscribe(ch).await;
        RedisOpOutcome::Unit
    }

    #[op2]
    async fn op_vael_redis_sub_close(
        state: Rc<RefCell<OpState>>,
        #[smi] sub_rid: ResourceId,
    ) -> RedisOpOutcome {
        let taken = state
            .borrow_mut()
            .resource_table
            .take::<RedisSubResource>(sub_rid)
            .ok();
        if let Some(res) = taken {
            res.sub.close().await;
        }
        RedisOpOutcome::Unit
    }

    #[op2]
    async fn op_vael_redis_close(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
    ) -> RedisOpOutcome {
        let taken = state
            .borrow_mut()
            .resource_table
            .take::<RedisClientResource>(rid)
            .ok();
        if let Some(res) = taken {
            res.client.close().await;
        }
        RedisOpOutcome::Unit
    }

    deno_core::extension!(
        vaeljs_redis,
        ops = [
            op_vael_redis_connect,
            op_vael_redis_command,
            op_vael_redis_set_with_opts,
            op_vael_redis_hgetall,
            op_vael_redis_lrange,
            op_vael_redis_expire,
            op_vael_redis_pipeline,
            op_vael_redis_subscribe,
            op_vael_redis_sub_next,
            op_vael_redis_sub_unsubscribe,
            op_vael_redis_sub_close,
            op_vael_redis_close,
        ],
        docs = "Opt-in async Redis RESP2/RESP3 host ops for `vael:redis`."
    );
}

#[cfg(feature = "vael-redis")]
pub(crate) use redis_ops::vaeljs_redis;

#[cfg(feature = "vael-redis")]
pub(crate) const REDIS_IMPL_SOURCE: &str = r#"const redis = (() => {
    const ops = Deno.core.ops;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const isArray = Array.isArray;
    const asyncDispose = typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null;
    class RedisError extends Error {
        constructor(code, message) {
            super(message);
            defineProperty(this, "name", { __proto__: null, value: "RedisError", writable: true, enumerable: false, configurable: true });
            defineProperty(this, "code", { __proto__: null, value: code, writable: true, enumerable: true, configurable: true });
        }
    }
    function unwrap(res) {
        if (res && res.ok) return res.value;
        if (res && res.name === "TypeError") throw new TypeError(res.message);
        if (res && res.name === "RangeError") throw new RangeError(res.message);
        throw new RedisError(res ? res.code : "VAEL_REDIS_IO", res ? res.message : "Redis operation failed");
    }
    function attachDispose(obj, fn) {
        if (asyncDispose !== null) {
            defineProperty(obj, asyncDispose, { __proto__: null, value: fn, enumerable: false, writable: false, configurable: false });
        }
        return freeze(obj);
    }
    async function connect(options) {
        const res = await ops.op_vael_redis_connect(options);
        if (!res || !res.ok) unwrap(res);
        const rid = res.id;
        let closed = false;
        const activeSubs = new Set();
        function ensureOpen() {
            if (closed) throw new RedisError("VAEL_REDIS_CLOSED", "Redis client is closed");
        }
        async function command(cmd, ...args) {
            ensureOpen();
            if (typeof cmd !== "string" || cmd.length === 0) throw new TypeError("Redis command must be a non-empty string");
            return unwrap(await ops.op_vael_redis_command(rid, [cmd, ...args]));
        }
        async function ping(message) {
            ensureOpen();
            return message === undefined ? command("PING") : command("PING", message);
        }
        async function get(key) { return command("GET", key); }
        async function set(key, value, opts) {
            ensureOpen();
            return unwrap(await ops.op_vael_redis_set_with_opts(rid, ["SET", key, value], opts));
        }
        async function del(...keys) {
            if (keys.length === 0) throw new TypeError("del requires at least one key");
            return command("DEL", ...keys);
        }
        async function exists(...keys) {
            if (keys.length === 0) throw new TypeError("exists requires at least one key");
            return command("EXISTS", ...keys);
        }
        async function expire(key, seconds) {
            ensureOpen();
            return unwrap(await ops.op_vael_redis_expire(rid, [key, seconds]));
        }
        async function incr(key) { return command("INCR", key); }
        async function hget(key, field) { return command("HGET", key, field); }
        async function hset(key, field, value) { return command("HSET", key, field, value); }
        async function hgetall(key) {
            ensureOpen();
            return unwrap(await ops.op_vael_redis_hgetall(rid, ["HGETALL", key]));
        }
        async function lpush(key, ...vals) {
            if (vals.length === 0) throw new TypeError("lpush requires at least one value");
            return command("LPUSH", key, ...vals);
        }
        async function rpush(key, ...vals) {
            if (vals.length === 0) throw new TypeError("rpush requires at least one value");
            return command("RPUSH", key, ...vals);
        }
        async function lpop(key) { return command("LPOP", key); }
        async function rpop(key) { return command("RPOP", key); }
        async function lrange(key, start, stop) {
            ensureOpen();
            return unwrap(await ops.op_vael_redis_lrange(rid, [key, start, stop]));
        }
        async function publish(channel, message) { return command("PUBLISH", channel, message); }
        async function subscribe(channels, onMessage) {
            ensureOpen();
            if (typeof onMessage !== "function") throw new TypeError("onMessage must be a function");
            const subRes = await ops.op_vael_redis_subscribe(rid, channels);
            if (!subRes || !subRes.ok) unwrap(subRes);
            const subRid = subRes.id;
            let subClosed = false;
            let closingPromise = null;
            const pump = (async () => {
                try {
                    while (!subClosed) {
                        const ev = await ops.op_vael_redis_sub_next(subRid);
                        if (!ev || !ev.ok || ev.done) break;
                        await onMessage(ev.message, ev.channel);
                    }
                } finally {
                    subClosed = true;
                    activeSubs.delete(closeSub);
                    await ops.op_vael_redis_sub_close(subRid);
                }
            })();
            async function closeSub() {
                if (closingPromise) return closingPromise;
                subClosed = true;
                activeSubs.delete(closeSub);
                closingPromise = (async () => {
                    await ops.op_vael_redis_sub_close(subRid);
                    await pump;
                })();
                return closingPromise;
            }
            async function unsubscribe(...unsubChannels) {
                if (subClosed) return;
                if (unsubChannels.length === 0) {
                    await closeSub();
                    return;
                }
                await ops.op_vael_redis_sub_unsubscribe(subRid, unsubChannels);
            }
            activeSubs.add(closeSub);
            return attachDispose({ unsubscribe, close: closeSub }, closeSub);
        }
        async function pipeline(commands) {
            ensureOpen();
            if (!isArray(commands)) throw new TypeError("pipeline commands must be an array");
            const raw = unwrap(await ops.op_vael_redis_pipeline(rid, commands));
            return raw.map((item) =>
                item && typeof item === "object" && item.__redisError === true
                    ? new RedisError(item.code, item.message)
                    : item
            );
        }
        async function close() {
            if (closed) return;
            closed = true;
            const subs = Array.from(activeSubs);
            activeSubs.clear();
            await Promise.allSettled(subs.map((fn) => fn()));
            await ops.op_vael_redis_close(rid);
        }
        return attachDispose({
            command, ping, get, set, del, exists, expire, incr,
            hget, hset, hgetall, lpush, rpush, lpop, rpop, lrange,
            publish, subscribe, pipeline, close,
        }, close);
    }
    return freeze({ RedisError, connect });
})();"#;

// ===========================================================================
// NATS (`vael-nats`)
// ===========================================================================
#[cfg(feature = "vael-nats")]
mod nats_ops {
    use super::*;

    struct NatsClientResource {
        client: NatsClient,
        counts: Arc<MessagingCounts>,
    }

    impl Drop for NatsClientResource {
        fn drop(&mut self) {
            self.counts.nats_clients.fetch_sub(1, Ordering::AcqRel);
        }
    }

    impl Resource for NatsClientResource {
        fn name(&self) -> Cow<'_, str> {
            "vael::nats::Client".into()
        }
    }

    struct NatsSubResource {
        sub: Arc<NatsSubscription>,
        counts: Arc<MessagingCounts>,
    }

    impl Drop for NatsSubResource {
        fn drop(&mut self) {
            self.counts.nats_subs.fetch_sub(1, Ordering::AcqRel);
        }
    }

    impl Resource for NatsSubResource {
        fn name(&self) -> Cow<'_, str> {
            "vael::nats::Subscription".into()
        }
    }

    struct NatsConnectInput(Result<NatsConfig, BindingFailure>);

    impl<'a> FromV8<'a> for NatsConnectInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_nats_config(scope, value)))
        }
    }

    fn parse_nats_config(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<NatsConfig, BindingFailure> {
        let mut cfg = NatsConfig::default();
        let mut has_host = false;
        parse_plain_object(scope, value, |s, key, val| match key {
            "host" => {
                cfg.host = required_string(s, val, MAX_HOST_BYTES, "host must be a string")?;
                has_host = true;
                Ok(())
            }
            "port" => {
                if !val.is_undefined() {
                    cfg.port = require_u64_in_range(
                        val,
                        1,
                        65535,
                        "port must be an integer",
                        "port must be between 1 and 65535",
                    )? as u16;
                }
                Ok(())
            }
            "user" => {
                cfg.user = optional_string(s, val, 1024, "user must be a string")?;
                Ok(())
            }
            "pass" => {
                if !val.is_undefined() {
                    cfg.pass = Some(copy_v8_secret_string(s, val, 16 * 1024)?);
                }
                Ok(())
            }
            "token" => {
                if !val.is_undefined() {
                    cfg.token = Some(copy_v8_secret_string(s, val, 16 * 1024)?);
                }
                Ok(())
            }
            "name" => {
                cfg.name = optional_string(s, val, 1024, "name must be a string")?;
                Ok(())
            }
            "tls" => {
                if !val.is_undefined() {
                    cfg.tls = require_bool(val, "tls must be a boolean")?;
                }
                Ok(())
            }
            "connectTimeoutMs" => {
                if !val.is_undefined() {
                    cfg.connect_timeout_ms = require_u64_in_range(
                        val,
                        1,
                        NATS_MAX_TIMEOUT_MS,
                        "connectTimeoutMs must be an integer",
                        "connectTimeoutMs must be between 1 and 300000",
                    )?;
                }
                Ok(())
            }
            "requestTimeoutMs" => {
                if !val.is_undefined() {
                    cfg.request_timeout_ms = require_u64_in_range(
                        val,
                        1,
                        NATS_MAX_TIMEOUT_MS,
                        "requestTimeoutMs must be an integer",
                        "requestTimeoutMs must be between 1 and 300000",
                    )?;
                }
                Ok(())
            }
            _ => Err(BindingFailure::Type("unknown NATS connect option")),
        })?;
        if !has_host {
            return Err(BindingFailure::Type("NATS connect requires options.host"));
        }
        let _ = (
            NATS_DEFAULT_CONNECT_TIMEOUT_MS,
            DEFAULT_NATS_PORT,
            NATS_DEFAULT_REQUEST_TIMEOUT_MS,
        );
        Ok(cfg)
    }

    fn parse_nats_headers(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<Vec<(String, String)>, BindingFailure> {
        let mut out = Vec::new();
        parse_plain_object(scope, value, |s, k, v| {
            const MAX_NATS_HEADERS: usize = 256;
            if v.is_array() {
                let arr = v8::Local::<v8::Array>::try_from(v)
                    .map_err(|_| BindingFailure::Type("header array invalid"))?;
                let len = arr.length() as usize;
                if len > MAX_NATS_HEADERS || out.len().saturating_add(len) > MAX_NATS_HEADERS {
                    return Err(BindingFailure::Range(
                        "NATS headers exceed maximum of 256 entries",
                    ));
                }
                for i in 0..arr.length() {
                    let elem = arr
                        .get_index(s, i)
                        .ok_or(BindingFailure::Type("header element missing"))?;
                    let str_val =
                        required_string(s, elem, 16 * 1024, "header value must be a string")?;
                    out.push((k.to_owned(), str_val));
                }
            } else {
                if out.len() >= MAX_NATS_HEADERS {
                    return Err(BindingFailure::Range(
                        "NATS headers exceed maximum of 256 entries",
                    ));
                }
                let str_val = required_string(s, v, 16 * 1024, "header value must be a string")?;
                out.push((k.to_owned(), str_val));
            }
            Ok(())
        })?;
        Ok(out)
    }

    struct NatsPubReqInput {
        subject: Result<String, BindingFailure>,
        payload: Result<Vec<u8>, BindingFailure>,
        reply: Result<Option<String>, BindingFailure>,
        headers: Result<Option<Vec<(String, String)>>, BindingFailure>,
        timeout_ms: Result<Option<u64>, BindingFailure>,
    }

    struct NatsPubInput(NatsPubReqInput);
    impl<'a> FromV8<'a> for NatsPubInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let mut subject = Err(BindingFailure::Type("subject must be a string"));
            let mut payload = Ok(Vec::new());
            let mut reply = Ok(None);
            let mut headers = Ok(None);
            let mut timeout_ms = Ok(None);
            if let Ok(arr) = v8::Local::<v8::Array>::try_from(value) {
                if let Some(s) = arr.get_index(scope, 0) {
                    subject = required_string(scope, s, 4096, "subject must be a string");
                }
                if let Some(p) = arr.get_index(scope, 1) {
                    payload = read_payload_bytes(scope, p, MAX_FRAME_BYTES);
                }
                if let Some(opts) = arr.get_index(scope, 2)
                    && !opts.is_undefined()
                {
                    let mut rep = None;
                    let mut hdrs = None;
                    let mut tmo = None;
                    let res = parse_plain_object(scope, opts, |s, k, v| match k {
                        "reply" => {
                            rep = optional_string(s, v, 4096, "reply must be a string")?;
                            Ok(())
                        }
                        "headers" => {
                            if !v.is_undefined() {
                                hdrs = Some(parse_nats_headers(s, v)?);
                            }
                            Ok(())
                        }
                        "timeoutMs" => {
                            if !v.is_undefined() {
                                tmo = Some(require_u64_in_range(
                                    v,
                                    1,
                                    NATS_MAX_TIMEOUT_MS,
                                    "timeoutMs must be an integer",
                                    "timeoutMs must be between 1 and 300000",
                                )?);
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown NATS publish/request option")),
                    });
                    if let Err(e) = res {
                        reply = Err(e.clone());
                        headers = Err(e.clone());
                        timeout_ms = Err(e);
                    } else {
                        reply = Ok(rep);
                        headers = Ok(hdrs);
                        timeout_ms = Ok(tmo);
                    }
                }
            }
            Ok(Self(NatsPubReqInput {
                subject,
                payload,
                reply,
                headers,
                timeout_ms,
            }))
        }
    }

    struct NatsSubInput(Result<(String, NatsSubscribeOptions), BindingFailure>);
    impl<'a> FromV8<'a> for NatsSubInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected subscribe args"));
                };
                let subj_val = arr
                    .get_index(scope, 0)
                    .ok_or(BindingFailure::Type("subject must be a string"))?;
                let subject = required_string(scope, subj_val, 4096, "subject must be a string")?;
                let mut opts = NatsSubscribeOptions::default();
                if let Some(opt_val) = arr.get_index(scope, 1)
                    && !opt_val.is_undefined()
                {
                    parse_plain_object(scope, opt_val, |s, k, v| match k {
                        "queue" => {
                            opts.queue = optional_string(s, v, 4096, "queue must be a string")?;
                            Ok(())
                        }
                        "max" => {
                            if !v.is_undefined() {
                                opts.max = Some(require_u64_in_range(
                                    v,
                                    1,
                                    MAX_SAFE_INTEGER_I64 as u64,
                                    "max must be an integer",
                                    "max must be a positive safe integer",
                                )?);
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown NATS subscribe option")),
                    })?;
                }
                Ok((subject, opts))
            })();
            Ok(Self(res))
        }
    }

    struct NatsJsonInput(Result<serde_json::Value, BindingFailure>);
    impl<'a> FromV8<'a> for NatsJsonInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(v8_to_json_value(scope, value, 0)))
        }
    }

    struct NatsJsPublishInput {
        subject: Result<String, BindingFailure>,
        payload: Result<Vec<u8>, BindingFailure>,
        msg_id: Result<Option<String>, BindingFailure>,
        timeout_ms: Result<Option<u64>, BindingFailure>,
    }
    impl<'a> FromV8<'a> for NatsJsPublishInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let mut subject = Err(BindingFailure::Type("subject must be a string"));
            let mut payload = Ok(Vec::new());
            let mut msg_id = Ok(None);
            let mut timeout_ms = Ok(None);
            if let Ok(arr) = v8::Local::<v8::Array>::try_from(value) {
                if let Some(s) = arr.get_index(scope, 0) {
                    subject = required_string(scope, s, 4096, "subject must be a string");
                }
                if let Some(p) = arr.get_index(scope, 1) {
                    payload = read_payload_bytes(scope, p, MAX_FRAME_BYTES);
                }
                if let Some(opts) = arr.get_index(scope, 2)
                    && !opts.is_undefined()
                {
                    let mut id = None;
                    let mut tmo = None;
                    let res = parse_plain_object(scope, opts, |s, k, v| match k {
                        "msgId" => {
                            id = optional_string(s, v, 1024, "msgId must be a string")?;
                            Ok(())
                        }
                        "timeoutMs" => {
                            if !v.is_undefined() {
                                tmo = Some(require_u64_in_range(
                                    v,
                                    1,
                                    NATS_MAX_TIMEOUT_MS,
                                    "timeoutMs must be an integer",
                                    "timeoutMs must be between 1 and 300000",
                                )?);
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown JetStream publish option")),
                    });
                    if let Err(e) = res {
                        msg_id = Err(e.clone());
                        timeout_ms = Err(e);
                    } else {
                        msg_id = Ok(id);
                        timeout_ms = Ok(tmo);
                    }
                }
            }
            Ok(Self {
                subject,
                payload,
                msg_id,
                timeout_ms,
            })
        }
    }

    struct NatsJsFetchInput(Result<(String, String, usize, u64), BindingFailure>);
    impl<'a> FromV8<'a> for NatsJsFetchInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected fetch args"));
                };
                let stream = required_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    256,
                    "stream must be a string",
                )?;
                let consumer = required_string(
                    scope,
                    arr.get_index(scope, 1)
                        .unwrap_or(v8::undefined(scope).into()),
                    256,
                    "consumer must be a string",
                )?;
                let mut max_messages = 1usize;
                let mut expires_ms = 5_000u64;
                if let Some(opts) = arr.get_index(scope, 2)
                    && !opts.is_undefined()
                {
                    parse_plain_object(scope, opts, |_s, k, v| match k {
                        "maxMessages" => {
                            if !v.is_undefined() {
                                max_messages = require_u64_in_range(
                                    v,
                                    1,
                                    10_000,
                                    "maxMessages must be an integer",
                                    "maxMessages must be between 1 and 10000",
                                )? as usize;
                            }
                            Ok(())
                        }
                        "expiresMs" => {
                            if !v.is_undefined() {
                                expires_ms = require_u64_in_range(
                                    v,
                                    1,
                                    NATS_MAX_TIMEOUT_MS,
                                    "expiresMs must be an integer",
                                    "expiresMs must be between 1 and 300000",
                                )?;
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown JetStream fetch option")),
                    })?;
                }
                Ok((stream, consumer, max_messages, expires_ms))
            })();
            Ok(Self(res))
        }
    }

    enum NatsOpOutcome {
        Id(ResourceId),
        Unit,
        Text(String),
        Message(NatsMessage),
        SubNext(Option<NatsMessage>),
        Messages(Vec<NatsMessage>),
        PubAck(JetStreamPubAck),
        Json(serde_json::Value),
        Err(BindingFailure),
    }

    fn nats_msg_to_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        msg: NatsMessage,
    ) -> Option<v8::Local<'s, v8::Object>> {
        let obj = v8::Object::new(scope);
        let subj = v8::String::new(scope, &msg.subject)?;
        set(scope, obj, "subject", subj.into());
        if let Some(rep) = msg.reply {
            let r = v8::String::new(scope, &rep)?;
            set(scope, obj, "reply", r.into());
        }
        let data = bytes_to_v8(scope, msg.payload)?;
        set(scope, obj, "data", data.into());
        if let Some(status) = msg.status {
            set(
                scope,
                obj,
                "status",
                v8::Number::new(scope, f64::from(status)).into(),
            );
        }
        if let Some(hdrs) = msg.headers {
            let h_obj = v8::Object::new(scope);
            let mut grouped: std::collections::BTreeMap<String, Vec<String>> =
                std::collections::BTreeMap::new();
            for (k, v) in hdrs {
                grouped.entry(k).or_default().push(v);
            }
            for (k, vals) in grouped {
                let arr = v8::Array::new(scope, vals.len() as i32);
                for (i, v) in vals.into_iter().enumerate() {
                    let vs = v8::String::new(scope, &v)?;
                    arr.set_index(scope, i as u32, vs.into());
                }
                set(scope, h_obj, &k, arr.into());
            }
            set(scope, obj, "headers", h_obj.into());
        }
        Some(obj)
    }

    impl<'a> ToV8<'a> for NatsOpOutcome {
        type Error = JsErrorBox;

        fn to_v8<'i>(
            self,
            scope: &mut v8::PinScope<'a, 'i>,
        ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
            let object = response(scope);
            match self {
                Self::Id(rid) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(
                        scope,
                        object,
                        "id",
                        v8::Number::new(scope, f64::from(rid)).into(),
                    );
                }
                Self::Unit => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                }
                Self::Text(t) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    if let Some(s) = v8::String::new(scope, &t) {
                        set(scope, object, "value", s.into());
                    }
                }
                Self::Message(m) => {
                    if let Some(js) = nats_msg_to_v8(scope, m) {
                        set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                        set(scope, object, "value", js.into());
                    }
                }
                Self::SubNext(opt) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    match opt {
                        Some(m) => {
                            if let Some(js) = nats_msg_to_v8(scope, m) {
                                set(scope, object, "value", js.into());
                            }
                        }
                        None => set(scope, object, "value", v8::null(scope).into()),
                    }
                }
                Self::Messages(msgs) => {
                    let arr = v8::Array::new(scope, msgs.len() as i32);
                    for (i, m) in msgs.into_iter().enumerate() {
                        if let Some(js) = nats_msg_to_v8(scope, m) {
                            arr.set_index(scope, i as u32, js.into());
                        }
                    }
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", arr.into());
                }
                Self::PubAck(ack) => {
                    let obj = v8::Object::new(scope);
                    if let Some(s) = v8::String::new(scope, &ack.stream) {
                        set(scope, obj, "stream", s.into());
                    }
                    set(
                        scope,
                        obj,
                        "seq",
                        v8::Number::new(scope, ack.seq as f64).into(),
                    );
                    set(
                        scope,
                        obj,
                        "duplicate",
                        v8::Boolean::new(scope, ack.duplicate).into(),
                    );
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", obj.into());
                }
                Self::Json(val) => {
                    if let Some(js) = json_to_v8(scope, &val) {
                        set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                        set(scope, object, "value", js);
                    }
                }
                Self::Err(err) => set_failure(scope, object, "NatsError", err),
            }
            Ok(object.into())
        }
    }

    fn get_nats_client(
        state: &Rc<RefCell<OpState>>,
        rid: ResourceId,
    ) -> Result<NatsClient, BindingFailure> {
        state
            .borrow()
            .resource_table
            .get::<NatsClientResource>(rid)
            .map(|r| r.client.clone())
            .map_err(|_| {
                BindingFailure::core_static("VAEL_NATS", "CLOSED", "NATS connection is closed")
            })
    }

    #[op2]
    async fn op_vael_nats_connect(
        state: Rc<RefCell<OpState>>,
        #[scoped] config: NatsConnectInput,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let cfg = match config.0 {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let counts = get_counts(&state);
        if !try_reserve_handle(&counts.nats_clients, MAX_OPEN_NATS_CLIENTS) {
            return NatsOpOutcome::Err(BindingFailure::core_static(
                "VAEL_NATS",
                "LIMIT",
                "maximum open NATS connections per isolate reached",
            ));
        }
        match NatsClient::connect(cfg).await {
            Ok(client) => {
                let rid = state
                    .borrow_mut()
                    .resource_table
                    .add(NatsClientResource { client, counts });
                NatsOpOutcome::Id(rid)
            }
            Err(err) => {
                counts.nats_clients.fetch_sub(1, Ordering::AcqRel);
                NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", err))
            }
        }
    }

    #[op2]
    async fn op_vael_nats_publish(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] input: NatsPubInput,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let subject = match input.0.subject {
            Ok(s) => s,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let payload = match input.0.payload {
            Ok(p) => p,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let reply = match input.0.reply {
            Ok(r) => r,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let headers = match input.0.headers {
            Ok(h) => h,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        if let Err(e) = input.0.timeout_ms {
            return NatsOpOutcome::Err(e);
        }
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client
            .publish(&subject, &payload, reply.as_deref(), headers.as_deref())
            .await
        {
            Ok(()) => NatsOpOutcome::Unit,
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    async fn op_vael_nats_request(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] input: NatsPubInput,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let subject = match input.0.subject {
            Ok(s) => s,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let payload = match input.0.payload {
            Ok(p) => p,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        if let Err(e) = input.0.reply {
            return NatsOpOutcome::Err(e);
        }
        let headers = match input.0.headers {
            Ok(h) => h,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let timeout_ms = match input.0.timeout_ms {
            Ok(t) => t,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client
            .request(&subject, &payload, headers.as_deref(), timeout_ms)
            .await
        {
            Ok(msg) => NatsOpOutcome::Message(msg),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    fn op_vael_nats_subscribe(
        state: &mut OpState,
        #[smi] rid: ResourceId,
        #[scoped] input: NatsSubInput,
    ) -> NatsOpOutcome {
        let (subject, opts) = match input.0 {
            Ok(v) => v,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        if !state.has::<MessagingState>() {
            state.put(MessagingState::default());
        }
        let counts = state.borrow::<MessagingState>().counts.clone();
        if !try_reserve_handle(&counts.nats_subs, MAX_OPEN_NATS_SUBS) {
            return NatsOpOutcome::Err(BindingFailure::core_static(
                "VAEL_NATS",
                "LIMIT",
                "maximum open NATS subscriptions per isolate reached",
            ));
        }
        let client = match state.resource_table.get::<NatsClientResource>(rid) {
            Ok(r) => r.client.clone(),
            Err(_) => {
                counts.nats_subs.fetch_sub(1, Ordering::AcqRel);
                return NatsOpOutcome::Err(BindingFailure::core_static(
                    "VAEL_NATS",
                    "CLOSED",
                    "NATS connection is closed",
                ));
            }
        };
        match client.subscribe(&subject, opts) {
            Ok(sub) => {
                let sub_rid = state.resource_table.add(NatsSubResource {
                    sub: Arc::new(sub),
                    counts,
                });
                NatsOpOutcome::Id(sub_rid)
            }
            Err(e) => {
                counts.nats_subs.fetch_sub(1, Ordering::AcqRel);
                NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e))
            }
        }
    }

    #[op2]
    async fn op_vael_nats_sub_next(
        state: Rc<RefCell<OpState>>,
        #[smi] sub_rid: ResourceId,
    ) -> NatsOpOutcome {
        let sub = match state
            .borrow()
            .resource_table
            .get::<NatsSubResource>(sub_rid)
        {
            Ok(r) => r.sub.clone(),
            Err(_) => return NatsOpOutcome::SubNext(None),
        };
        NatsOpOutcome::SubNext(sub.next().await)
    }

    #[op2]
    async fn op_vael_nats_sub_unsubscribe(
        state: Rc<RefCell<OpState>>,
        #[smi] sub_rid: ResourceId,
    ) -> NatsOpOutcome {
        let taken = state
            .borrow_mut()
            .resource_table
            .take::<NatsSubResource>(sub_rid)
            .ok();
        if let Some(res) = taken {
            let _ = res.sub.unsubscribe().await;
        }
        NatsOpOutcome::Unit
    }

    #[op2]
    async fn op_vael_nats_flush(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client.flush().await {
            Ok(()) => NatsOpOutcome::Unit,
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    async fn op_vael_nats_js_publish(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] input: NatsJsPublishInput,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let subject = match input.subject {
            Ok(s) => s,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let payload = match input.payload {
            Ok(p) => p,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let msg_id = match input.msg_id {
            Ok(m) => m,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let timeout_ms = match input.timeout_ms {
            Ok(t) => t,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client
            .jetstream()
            .publish(&subject, &payload, msg_id.as_deref(), timeout_ms)
            .await
        {
            Ok(ack) => NatsOpOutcome::PubAck(ack),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    async fn op_vael_nats_js_stream_info(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] stream: BoundedString<4096>,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let stream = match stream.0 {
            Ok(s) => s,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client.jetstream().stream_info(&stream).await {
            Ok(v) => NatsOpOutcome::Json(v),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    async fn op_vael_nats_js_create_stream(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] config: NatsJsonInput,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let cfg = match config.0 {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client.jetstream().create_stream(cfg).await {
            Ok(v) => NatsOpOutcome::Json(v),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    async fn op_vael_nats_js_delete_stream(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] stream: BoundedString<4096>,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let stream = match stream.0 {
            Ok(s) => s,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client.jetstream().delete_stream(&stream).await {
            Ok(v) => NatsOpOutcome::Json(v),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    async fn op_vael_nats_js_create_consumer(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] stream: BoundedString<4096>,
        #[scoped] config: NatsJsonInput,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let stream = match stream.0 {
            Ok(s) => s,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let cfg = match config.0 {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client.jetstream().create_consumer(&stream, cfg).await {
            Ok(v) => NatsOpOutcome::Json(v),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    async fn op_vael_nats_js_fetch(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] input: NatsJsFetchInput,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let (stream, consumer, max_messages, expires_ms) = match input.0 {
            Ok(v) => v,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client
            .jetstream()
            .fetch(&stream, &consumer, max_messages, expires_ms)
            .await
        {
            Ok(msgs) => NatsOpOutcome::Messages(msgs),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    struct NatsBytesInput(Result<Vec<u8>, BindingFailure>);
    impl<'a> FromV8<'a> for NatsBytesInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(read_uint8_array(scope, value, MAX_FRAME_BYTES)))
        }
    }

    #[op2]
    fn op_vael_nats_decode_utf8(#[scoped] input: NatsBytesInput) -> NatsOpOutcome {
        let bytes = match input.0 {
            Ok(b) => b,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match String::from_utf8(bytes) {
            Ok(s) => NatsOpOutcome::Text(s),
            Err(_) => NatsOpOutcome::Err(BindingFailure::Type("payload is not valid UTF-8")),
        }
    }

    #[op2]
    async fn op_vael_nats_close(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
    ) -> NatsOpOutcome {
        let taken = state
            .borrow_mut()
            .resource_table
            .take::<NatsClientResource>(rid)
            .ok();
        if let Some(res) = taken {
            res.client.close().await;
        }
        NatsOpOutcome::Unit
    }

    deno_core::extension!(
        vaeljs_nats,
        ops = [
            op_vael_nats_connect,
            op_vael_nats_publish,
            op_vael_nats_request,
            op_vael_nats_subscribe,
            op_vael_nats_sub_next,
            op_vael_nats_sub_unsubscribe,
            op_vael_nats_flush,
            op_vael_nats_js_publish,
            op_vael_nats_js_stream_info,
            op_vael_nats_js_create_stream,
            op_vael_nats_js_delete_stream,
            op_vael_nats_js_create_consumer,
            op_vael_nats_js_fetch,
            op_vael_nats_decode_utf8,
            op_vael_nats_close,
        ],
        docs = "Opt-in async NATS + JetStream host ops for `vael:nats`."
    );
}

#[cfg(feature = "vael-nats")]
pub(crate) use nats_ops::vaeljs_nats;

#[cfg(feature = "vael-nats")]
pub(crate) const NATS_IMPL_SOURCE: &str = r#"const nats = (() => {
    const ops = Deno.core.ops;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const asyncDispose = typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null;
    const asyncIteratorSym = typeof Symbol.asyncIterator === "symbol" ? Symbol.asyncIterator : null;
    class NatsError extends Error {
        constructor(code, message) {
            super(message);
            defineProperty(this, "name", { __proto__: null, value: "NatsError", writable: true, enumerable: false, configurable: true });
            defineProperty(this, "code", { __proto__: null, value: code, writable: true, enumerable: true, configurable: true });
        }
    }
    function unwrap(res) {
        if (res && res.ok) return res.value;
        if (res && res.name === "TypeError") throw new TypeError(res.message);
        if (res && res.name === "RangeError") throw new RangeError(res.message);
        throw new NatsError(res ? res.code : "VAEL_NATS_IO", res ? res.message : "NATS operation failed");
    }
    function attachDispose(obj, fn) {
        if (asyncDispose !== null) {
            defineProperty(obj, asyncDispose, { __proto__: null, value: fn, enumerable: false, writable: false, configurable: false });
        }
        return freeze(obj);
    }
    function decorateMsg(raw, rid) {
        if (!raw) return null;
        const msg = {
            subject: raw.subject,
            reply: raw.reply,
            data: raw.data,
            headers: raw.headers,
            status: raw.status,
            string() { return unwrap(ops.op_vael_nats_decode_utf8(raw.data)); },
            json() { return JSON.parse(unwrap(ops.op_vael_nats_decode_utf8(raw.data))); },
            async respond(payload, opts) {
                if (!raw.reply) throw new NatsError("VAEL_NATS_CONFIG", "message has no reply subject");
                await unwrap(await ops.op_vael_nats_publish(rid, [raw.reply, payload, opts]));
            },
            async ack() {
                if (!raw.reply) return;
                await unwrap(await ops.op_vael_nats_publish(rid, [raw.reply, "+ACK"]));
            },
            async nak() {
                if (!raw.reply) return;
                await unwrap(await ops.op_vael_nats_publish(rid, [raw.reply, "-NAK"]));
            },
            async term() {
                if (!raw.reply) return;
                await unwrap(await ops.op_vael_nats_publish(rid, [raw.reply, "+TERM"]));
            },
            async inProgress() {
                if (!raw.reply) return;
                await unwrap(await ops.op_vael_nats_publish(rid, [raw.reply, "+WPI"]));
            },
        };
        return freeze(msg);
    }
    async function connect(options) {
        const res = await ops.op_vael_nats_connect(options);
        if (!res || !res.ok) unwrap(res);
        const rid = res.id;
        let closed = false;
        const activeSubs = new Set();
        function ensureOpen() {
            if (closed) throw new NatsError("VAEL_NATS_CLOSED", "NATS connection is closed");
        }
        async function publish(subject, payload, opts) {
            ensureOpen();
            unwrap(await ops.op_vael_nats_publish(rid, [subject, payload, opts]));
        }
        async function request(subject, payload, opts) {
            ensureOpen();
            const raw = unwrap(await ops.op_vael_nats_request(rid, [subject, payload, opts]));
            return decorateMsg(raw, rid);
        }
        function subscribe(subject, opts) {
            ensureOpen();
            const subRes = ops.op_vael_nats_subscribe(rid, [subject, opts]);
            if (!subRes || !subRes.ok) unwrap(subRes);
            const subRid = subRes.id;
            let unsubbed = false;
            async function unsubscribe() {
                if (unsubbed) return;
                unsubbed = true;
                activeSubs.delete(unsubscribe);
                await ops.op_vael_nats_sub_unsubscribe(subRid);
            }
            async function next() {
                if (unsubbed || closed) return null;
                const raw = unwrap(await ops.op_vael_nats_sub_next(subRid));
                if (raw === null) {
                    await unsubscribe();
                    return null;
                }
                return decorateMsg(raw, rid);
            }
            activeSubs.add(unsubscribe);
            const subObj = { next, unsubscribe };
            if (asyncIteratorSym !== null) {
                defineProperty(subObj, asyncIteratorSym, {
                    __proto__: null,
                    value() {
                        return {
                            async next() {
                                const val = await next();
                                return val === null ? { value: undefined, done: true } : { value: val, done: false };
                            },
                            async return() {
                                await unsubscribe();
                                return { value: undefined, done: true };
                            },
                        };
                    },
                    enumerable: false,
                    configurable: true,
                });
            }
            return freeze(subObj);
        }
        async function flush() {
            ensureOpen();
            unwrap(await ops.op_vael_nats_flush(rid));
        }
        function jetstream() {
            ensureOpen();
            return freeze({
                async publish(subject, payload, opts) {
                    ensureOpen();
                    return unwrap(await ops.op_vael_nats_js_publish(rid, [subject, payload, opts]));
                },
                async streamInfo(stream) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new TypeError("stream must be a string");
                    return unwrap(await ops.op_vael_nats_js_stream_info(rid, stream));
                },
                async createStream(config) {
                    ensureOpen();
                    return unwrap(await ops.op_vael_nats_js_create_stream(rid, config));
                },
                async deleteStream(stream) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new TypeError("stream must be a string");
                    return unwrap(await ops.op_vael_nats_js_delete_stream(rid, stream));
                },
                async createConsumer(stream, config) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new TypeError("stream must be a string");
                    return unwrap(await ops.op_vael_nats_js_create_consumer(rid, stream, config));
                },
                async fetch(stream, consumer, opts) {
                    ensureOpen();
                    const rawList = unwrap(await ops.op_vael_nats_js_fetch(rid, [stream, consumer, opts]));
                    return rawList.map((m) => decorateMsg(m, rid));
                },
            });
        }
        async function close() {
            if (closed) return;
            closed = true;
            const subs = Array.from(activeSubs);
            activeSubs.clear();
            await Promise.allSettled(subs.map((fn) => fn()));
            await ops.op_vael_nats_close(rid);
        }
        return attachDispose({
            publish, request, subscribe, flush, jetstream, close,
        }, close);
    }
    return freeze({ NatsError, connect });
})();"#;

// ===========================================================================
// AMQP 0-9-1 (`vael-amqp`)
// ===========================================================================
#[cfg(feature = "vael-amqp")]
mod amqp_ops {
    use super::*;

    struct AmqpConnResource {
        conn: AmqpConnection,
        counts: Arc<MessagingCounts>,
    }

    impl Drop for AmqpConnResource {
        fn drop(&mut self) {
            self.counts.amqp_conns.fetch_sub(1, Ordering::AcqRel);
        }
    }

    impl Resource for AmqpConnResource {
        fn name(&self) -> Cow<'_, str> {
            "vael::amqp::Connection".into()
        }
    }

    struct AmqpChannelResource {
        channel: AmqpChannel,
        counts: Arc<MessagingCounts>,
    }

    impl Drop for AmqpChannelResource {
        fn drop(&mut self) {
            self.counts.amqp_channels.fetch_sub(1, Ordering::AcqRel);
        }
    }

    impl Resource for AmqpChannelResource {
        fn name(&self) -> Cow<'_, str> {
            "vael::amqp::Channel".into()
        }
    }

    struct AmqpConsumerResource {
        consumer: Arc<AmqpConsumer>,
    }

    impl Resource for AmqpConsumerResource {
        fn name(&self) -> Cow<'_, str> {
            "vael::amqp::Consumer".into()
        }
    }

    struct AmqpConnectInput(Result<AmqpConfig, BindingFailure>);

    impl<'a> FromV8<'a> for AmqpConnectInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_amqp_config(scope, value)))
        }
    }

    fn parse_amqp_config(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<AmqpConfig, BindingFailure> {
        let mut cfg = AmqpConfig::default();
        let mut has_host = false;
        let mut explicit_port: Option<u16> = None;
        parse_plain_object(scope, value, |s, key, val| match key {
            "host" => {
                cfg.host = required_string(s, val, MAX_HOST_BYTES, "host must be a string")?;
                has_host = true;
                Ok(())
            }
            "port" => {
                if !val.is_undefined() {
                    explicit_port = Some(require_u64_in_range(
                        val,
                        1,
                        65535,
                        "port must be an integer",
                        "port must be between 1 and 65535",
                    )? as u16);
                }
                Ok(())
            }
            "vhost" => {
                if !val.is_undefined() {
                    cfg.vhost = required_string(s, val, 255, "vhost must be a string")?;
                }
                Ok(())
            }
            "username" => {
                if !val.is_undefined() {
                    cfg.username = required_string(s, val, 255, "username must be a string")?;
                }
                Ok(())
            }
            "password" => {
                if !val.is_undefined() {
                    cfg.password = copy_v8_secret_string(s, val, 16 * 1024)?;
                }
                Ok(())
            }
            "tls" => {
                if !val.is_undefined() {
                    cfg.tls = require_bool(val, "tls must be a boolean")?;
                }
                Ok(())
            }
            "heartbeatSecs" => {
                if !val.is_undefined() {
                    cfg.heartbeat_secs = require_u64_in_range(
                        val,
                        0,
                        65535,
                        "heartbeatSecs must be an integer",
                        "heartbeatSecs must be between 0 and 65535",
                    )? as u16;
                }
                Ok(())
            }
            "frameMax" => {
                if !val.is_undefined() {
                    cfg.frame_max = require_u64_in_range(
                        val,
                        u64::from(MIN_FRAME_MAX),
                        u64::from(MAX_FRAME_MAX),
                        "frameMax must be an integer",
                        "frameMax must be between 4096 and 16777216",
                    )? as u32;
                }
                Ok(())
            }
            "connectTimeoutMs" => {
                if !val.is_undefined() {
                    cfg.connect_timeout_ms = require_u64_in_range(
                        val,
                        1,
                        AMQP_MAX_TIMEOUT_MS,
                        "connectTimeoutMs must be an integer",
                        "connectTimeoutMs must be between 1 and 300000",
                    )?;
                }
                Ok(())
            }
            "commandTimeoutMs" => {
                if !val.is_undefined() {
                    cfg.command_timeout_ms = require_u64_in_range(
                        val,
                        1,
                        AMQP_MAX_TIMEOUT_MS,
                        "commandTimeoutMs must be an integer",
                        "commandTimeoutMs must be between 1 and 300000",
                    )?;
                }
                Ok(())
            }
            _ => Err(BindingFailure::Type("unknown AMQP connect option")),
        })?;
        if !has_host {
            return Err(BindingFailure::Type("AMQP connect requires options.host"));
        }
        cfg.port = explicit_port.unwrap_or(if cfg.tls {
            DEFAULT_AMQPS_PORT
        } else {
            DEFAULT_AMQP_PORT
        });
        let _ = (
            AMQP_DEFAULT_CONNECT_TIMEOUT_MS,
            AMQP_DEFAULT_COMMAND_TIMEOUT_MS,
            DEFAULT_FRAME_MAX,
            DEFAULT_HEARTBEAT_SECS,
        );
        Ok(cfg)
    }

    const MAX_AMQP_FIELD_ELEMENTS: usize = 4096;

    fn v8_to_amqp_field(
        scope: &v8::PinScope<'_, '_>,
        val: v8::Local<'_, v8::Value>,
        depth: usize,
        budget: &mut usize,
    ) -> Result<AmqpFieldValue, BindingFailure> {
        if depth >= MAX_FIELD_TABLE_DEPTH {
            return Err(BindingFailure::Range(
                "AMQP field table exceeds maximum depth of 16",
            ));
        }
        if *budget == 0 {
            return Err(BindingFailure::Range(
                "AMQP field table exceeds maximum element budget",
            ));
        }
        *budget -= 1;
        if val.is_null() || val.is_undefined() {
            return Ok(AmqpFieldValue::Void);
        }
        if val.is_boolean() {
            return Ok(AmqpFieldValue::Bool(val.boolean_value(scope)));
        }
        if let Ok(num) = v8::Local::<v8::Number>::try_from(val) {
            let v = num.value();
            if !v.is_finite() {
                return Err(BindingFailure::Range("AMQP field number must be finite"));
            }
            if v.fract() == 0.0 && v >= f64::from(i32::MIN) && v <= f64::from(i32::MAX) {
                return Ok(AmqpFieldValue::I32(v as i32));
            }
            if v.fract() == 0.0 && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&v) {
                return Ok(AmqpFieldValue::I64(v as i64));
            }
            return Ok(AmqpFieldValue::F64(v));
        }
        if let Ok(s) = v8::Local::<v8::String>::try_from(val) {
            return Ok(AmqpFieldValue::LongString(
                copy_v8_string(scope, s, MAX_FRAME_BYTES)?.into_bytes(),
            ));
        }
        if val.is_uint8_array() {
            return Ok(AmqpFieldValue::LongString(read_uint8_array(
                scope,
                val,
                MAX_FRAME_BYTES,
            )?));
        }
        if val.is_array() {
            let arr = v8::Local::<v8::Array>::try_from(val)
                .map_err(|_| BindingFailure::Type("expected array"))?;
            let len = arr.length() as usize;
            if len > MAX_AMQP_FIELD_ELEMENTS || len > *budget {
                return Err(BindingFailure::Range(
                    "AMQP field array exceeds maximum element budget",
                ));
            }
            let mut items = Vec::with_capacity(len.min(128));
            for i in 0..arr.length() {
                let elem = arr
                    .get_index(scope, i)
                    .ok_or(BindingFailure::Type("array element missing"))?;
                items.push(v8_to_amqp_field(scope, elem, depth + 1, budget)?);
            }
            return Ok(AmqpFieldValue::Array(items));
        }
        let mut entries = Vec::new();
        parse_plain_object(scope, val, |s, k, v| {
            entries.push((k.to_owned(), v8_to_amqp_field(s, v, depth + 1, budget)?));
            Ok(())
        })?;
        Ok(AmqpFieldValue::Table(entries))
    }

    fn parse_amqp_table(
        scope: &v8::PinScope<'_, '_>,
        val: v8::Local<'_, v8::Value>,
    ) -> Result<Vec<(String, AmqpFieldValue)>, BindingFailure> {
        let mut entries = Vec::new();
        let mut budget = MAX_AMQP_FIELD_ELEMENTS;
        parse_plain_object(scope, val, |s, k, v| {
            if k.len() > 255 {
                return Err(BindingFailure::Range(
                    "AMQP field table key exceeds 255 bytes",
                ));
            }
            entries.push((k.to_owned(), v8_to_amqp_field(s, v, 1, &mut budget)?));
            Ok(())
        })?;
        Ok(entries)
    }

    fn amqp_field_to_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: AmqpFieldValue,
    ) -> Option<v8::Local<'s, v8::Value>> {
        match val {
            AmqpFieldValue::Bool(b) => Some(v8::Boolean::new(scope, b).into()),
            AmqpFieldValue::I8(v) => Some(v8::Number::new(scope, f64::from(v)).into()),
            AmqpFieldValue::U8(v) => Some(v8::Number::new(scope, f64::from(v)).into()),
            AmqpFieldValue::I16(v) => Some(v8::Number::new(scope, f64::from(v)).into()),
            AmqpFieldValue::U16(v) => Some(v8::Number::new(scope, f64::from(v)).into()),
            AmqpFieldValue::I32(v) => Some(v8::Number::new(scope, f64::from(v)).into()),
            AmqpFieldValue::U32(v) => Some(v8::Number::new(scope, f64::from(v)).into()),
            AmqpFieldValue::I64(v) => {
                if (-MAX_SAFE_INTEGER_I64..=MAX_SAFE_INTEGER_I64).contains(&v) {
                    Some(v8::Number::new(scope, v as f64).into())
                } else {
                    Some(v8::BigInt::new_from_i64(scope, v).into())
                }
            }
            AmqpFieldValue::F32(v) => Some(v8::Number::new(scope, f64::from(v)).into()),
            AmqpFieldValue::F64(v) => Some(v8::Number::new(scope, v).into()),
            AmqpFieldValue::Decimal { scale, value } => {
                let f = f64::from(value) / 10f64.powi(i32::from(scale));
                Some(v8::Number::new(scope, f).into())
            }
            AmqpFieldValue::LongString(b) => {
                if let Ok(s) = std::str::from_utf8(&b) {
                    v8::String::new(scope, s).map(Into::into)
                } else {
                    bytes_to_v8(scope, b).map(Into::into)
                }
            }
            AmqpFieldValue::Timestamp(ts) => Some(v8::Number::new(scope, ts as f64).into()),
            AmqpFieldValue::Table(entries) => {
                let obj = v8::Object::new(scope);
                for (k, v) in entries {
                    let jv = amqp_field_to_v8(scope, v)?;
                    set(scope, obj, &k, jv);
                }
                Some(obj.into())
            }
            AmqpFieldValue::Array(items) => {
                let arr = v8::Array::new(scope, items.len() as i32);
                for (i, item) in items.into_iter().enumerate() {
                    let jv = amqp_field_to_v8(scope, item)?;
                    arr.set_index(scope, i as u32, jv);
                }
                Some(arr.into())
            }
            AmqpFieldValue::Void => Some(v8::null(scope).into()),
        }
    }

    struct AmqpDeclareExchangeInput(
        Result<(String, String, ExchangeDeclareOptions), BindingFailure>,
    );
    impl<'a> FromV8<'a> for AmqpDeclareExchangeInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected declareExchange args"));
                };
                let name = required_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "exchange name must be a string",
                )?;
                let kind = required_string(
                    scope,
                    arr.get_index(scope, 1)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "exchange type must be a string",
                )?;
                let mut opts = ExchangeDeclareOptions::default();
                if let Some(o) = arr.get_index(scope, 2)
                    && !o.is_undefined()
                {
                    parse_plain_object(scope, o, |s, k, v| match k {
                        "passive" => {
                            if !v.is_undefined() {
                                opts.passive = require_bool(v, "passive must be a boolean")?;
                            }
                            Ok(())
                        }
                        "durable" => {
                            if !v.is_undefined() {
                                opts.durable = require_bool(v, "durable must be a boolean")?;
                            }
                            Ok(())
                        }
                        "autoDelete" => {
                            if !v.is_undefined() {
                                opts.auto_delete = require_bool(v, "autoDelete must be a boolean")?;
                            }
                            Ok(())
                        }
                        "internal" => {
                            if !v.is_undefined() {
                                opts.internal = require_bool(v, "internal must be a boolean")?;
                            }
                            Ok(())
                        }
                        "nowait" => {
                            if !v.is_undefined() {
                                opts.nowait = require_bool(v, "nowait must be a boolean")?;
                            }
                            Ok(())
                        }
                        "arguments" => {
                            if !v.is_undefined() {
                                opts.arguments = parse_amqp_table(s, v)?;
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown declareExchange option")),
                    })?;
                }
                Ok((name, kind, opts))
            })();
            Ok(Self(res))
        }
    }

    struct AmqpDeleteExchangeInput(Result<(String, bool, bool), BindingFailure>);
    impl<'a> FromV8<'a> for AmqpDeleteExchangeInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected deleteExchange args"));
                };
                let name = required_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "exchange name must be a string",
                )?;
                let mut if_unused = false;
                let mut nowait = false;
                if let Some(o) = arr.get_index(scope, 1)
                    && !o.is_undefined()
                {
                    parse_plain_object(scope, o, |_s, k, v| match k {
                        "ifUnused" => {
                            if !v.is_undefined() {
                                if_unused = require_bool(v, "ifUnused must be a boolean")?;
                            }
                            Ok(())
                        }
                        "nowait" => {
                            if !v.is_undefined() {
                                nowait = require_bool(v, "nowait must be a boolean")?;
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown deleteExchange option")),
                    })?;
                }
                Ok((name, if_unused, nowait))
            })();
            Ok(Self(res))
        }
    }

    struct AmqpDeclareQueueInput(Result<(String, QueueDeclareOptions), BindingFailure>);
    impl<'a> FromV8<'a> for AmqpDeclareQueueInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected declareQueue args"));
                };
                let name = optional_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "queue name must be a string",
                )?
                .unwrap_or_default();
                let mut opts = QueueDeclareOptions::default();
                if let Some(o) = arr.get_index(scope, 1)
                    && !o.is_undefined()
                {
                    parse_plain_object(scope, o, |s, k, v| match k {
                        "passive" => {
                            if !v.is_undefined() {
                                opts.passive = require_bool(v, "passive must be a boolean")?;
                            }
                            Ok(())
                        }
                        "durable" => {
                            if !v.is_undefined() {
                                opts.durable = require_bool(v, "durable must be a boolean")?;
                            }
                            Ok(())
                        }
                        "exclusive" => {
                            if !v.is_undefined() {
                                opts.exclusive = require_bool(v, "exclusive must be a boolean")?;
                            }
                            Ok(())
                        }
                        "autoDelete" => {
                            if !v.is_undefined() {
                                opts.auto_delete = require_bool(v, "autoDelete must be a boolean")?;
                            }
                            Ok(())
                        }
                        "nowait" => {
                            if !v.is_undefined() {
                                opts.nowait = require_bool(v, "nowait must be a boolean")?;
                            }
                            Ok(())
                        }
                        "arguments" => {
                            if !v.is_undefined() {
                                opts.arguments = parse_amqp_table(s, v)?;
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown declareQueue option")),
                    })?;
                }
                Ok((name, opts))
            })();
            Ok(Self(res))
        }
    }

    struct AmqpDeleteQueueInput(Result<(String, bool, bool, bool), BindingFailure>);
    impl<'a> FromV8<'a> for AmqpDeleteQueueInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected deleteQueue args"));
                };
                let name = required_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "queue name must be a string",
                )?;
                let mut if_unused = false;
                let mut if_empty = false;
                let mut nowait = false;
                if let Some(o) = arr.get_index(scope, 1)
                    && !o.is_undefined()
                {
                    parse_plain_object(scope, o, |_s, k, v| match k {
                        "ifUnused" => {
                            if !v.is_undefined() {
                                if_unused = require_bool(v, "ifUnused must be a boolean")?;
                            }
                            Ok(())
                        }
                        "ifEmpty" => {
                            if !v.is_undefined() {
                                if_empty = require_bool(v, "ifEmpty must be a boolean")?;
                            }
                            Ok(())
                        }
                        "nowait" => {
                            if !v.is_undefined() {
                                nowait = require_bool(v, "nowait must be a boolean")?;
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown deleteQueue option")),
                    })?;
                }
                Ok((name, if_unused, if_empty, nowait))
            })();
            Ok(Self(res))
        }
    }

    type AmqpBindArgs = (String, String, String, Vec<(String, AmqpFieldValue)>);
    struct AmqpBindInput(Result<AmqpBindArgs, BindingFailure>);
    impl<'a> FromV8<'a> for AmqpBindInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected bindQueue args"));
                };
                let q = required_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "queue must be a string",
                )?;
                let ex = required_string(
                    scope,
                    arr.get_index(scope, 1)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "exchange must be a string",
                )?;
                let rk = required_string(
                    scope,
                    arr.get_index(scope, 2)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "routingKey must be a string",
                )?;
                let args = match arr.get_index(scope, 3) {
                    Some(v) if !v.is_undefined() => parse_amqp_table(scope, v)?,
                    _ => Vec::new(),
                };
                Ok((q, ex, rk, args))
            })();
            Ok(Self(res))
        }
    }

    type AmqpPublishArgs = (String, String, Vec<u8>, bool, bool, BasicProperties);
    struct AmqpPublishInput(Result<AmqpPublishArgs, BindingFailure>);
    impl<'a> FromV8<'a> for AmqpPublishInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected publish args"));
                };
                let ex = required_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "exchange must be a string",
                )?;
                let rk = required_string(
                    scope,
                    arr.get_index(scope, 1)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "routingKey must be a string",
                )?;
                let content = read_payload_bytes(
                    scope,
                    arr.get_index(scope, 2)
                        .unwrap_or(v8::undefined(scope).into()),
                    MAX_FRAME_BYTES,
                )?;
                let mut mandatory = false;
                let mut immediate = false;
                let mut props = BasicProperties::default();
                if let Some(o) = arr.get_index(scope, 3)
                    && !o.is_undefined()
                {
                    parse_plain_object(scope, o, |s, k, v| match k {
                        "mandatory" => {
                            if !v.is_undefined() {
                                mandatory = require_bool(v, "mandatory must be a boolean")?;
                            }
                            Ok(())
                        }
                        "immediate" => {
                            if !v.is_undefined() {
                                immediate = require_bool(v, "immediate must be a boolean")?;
                            }
                            Ok(())
                        }
                        "contentType" => {
                            props.content_type =
                                optional_string(s, v, 255, "contentType must be a string")?;
                            Ok(())
                        }
                        "contentEncoding" => {
                            props.content_encoding =
                                optional_string(s, v, 255, "contentEncoding must be a string")?;
                            Ok(())
                        }
                        "headers" => {
                            if !v.is_undefined() {
                                props.headers = Some(parse_amqp_table(s, v)?);
                            }
                            Ok(())
                        }
                        "deliveryMode" => {
                            if !v.is_undefined() {
                                props.delivery_mode = Some(require_u64_in_range(
                                    v,
                                    1,
                                    2,
                                    "deliveryMode must be 1 or 2",
                                    "deliveryMode must be 1 or 2",
                                )?
                                    as u8);
                            }
                            Ok(())
                        }
                        "priority" => {
                            if !v.is_undefined() {
                                props.priority = Some(require_u64_in_range(
                                    v,
                                    0,
                                    9,
                                    "priority must be an integer",
                                    "priority must be between 0 and 9",
                                )? as u8);
                            }
                            Ok(())
                        }
                        "correlationId" => {
                            props.correlation_id =
                                optional_string(s, v, 255, "correlationId must be a string")?;
                            Ok(())
                        }
                        "replyTo" => {
                            props.reply_to =
                                optional_string(s, v, 255, "replyTo must be a string")?;
                            Ok(())
                        }
                        "expiration" => {
                            props.expiration =
                                optional_string(s, v, 255, "expiration must be a string")?;
                            Ok(())
                        }
                        "messageId" => {
                            props.message_id =
                                optional_string(s, v, 255, "messageId must be a string")?;
                            Ok(())
                        }
                        "timestamp" => {
                            if !v.is_undefined() {
                                props.timestamp = Some(require_u64_in_range(
                                    v,
                                    0,
                                    MAX_SAFE_INTEGER_I64 as u64,
                                    "timestamp must be an integer",
                                    "timestamp must be a non-negative safe integer",
                                )?);
                            }
                            Ok(())
                        }
                        "type" => {
                            props.kind = optional_string(s, v, 255, "type must be a string")?;
                            Ok(())
                        }
                        "userId" => {
                            props.user_id = optional_string(s, v, 255, "userId must be a string")?;
                            Ok(())
                        }
                        "appId" => {
                            props.app_id = optional_string(s, v, 255, "appId must be a string")?;
                            Ok(())
                        }
                        "clusterId" => {
                            props.cluster_id =
                                optional_string(s, v, 255, "clusterId must be a string")?;
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown AMQP publish option")),
                    })?;
                }
                Ok((ex, rk, content, mandatory, immediate, props))
            })();
            Ok(Self(res))
        }
    }

    struct AmqpGetInput(Result<(String, bool), BindingFailure>);
    impl<'a> FromV8<'a> for AmqpGetInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected get args"));
                };
                let queue = required_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "queue must be a string",
                )?;
                let mut no_ack = false;
                if let Some(o) = arr.get_index(scope, 1)
                    && !o.is_undefined()
                {
                    parse_plain_object(scope, o, |_s, k, v| match k {
                        "noAck" => {
                            if !v.is_undefined() {
                                no_ack = require_bool(v, "noAck must be a boolean")?;
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown AMQP get option")),
                    })?;
                }
                Ok((queue, no_ack))
            })();
            Ok(Self(res))
        }
    }

    struct AmqpConsumeInput(Result<(String, ConsumeOptions), BindingFailure>);
    impl<'a> FromV8<'a> for AmqpConsumeInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected consume args"));
                };
                let queue = required_string(
                    scope,
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    255,
                    "queue must be a string",
                )?;
                let mut opts = ConsumeOptions::default();
                if let Some(o) = arr.get_index(scope, 1)
                    && !o.is_undefined()
                {
                    parse_plain_object(scope, o, |s, k, v| match k {
                        "consumerTag" => {
                            if !v.is_undefined() {
                                opts.consumer_tag =
                                    required_string(s, v, 255, "consumerTag must be a string")?;
                            }
                            Ok(())
                        }
                        "noLocal" => {
                            if !v.is_undefined() {
                                opts.no_local = require_bool(v, "noLocal must be a boolean")?;
                            }
                            Ok(())
                        }
                        "noAck" => {
                            if !v.is_undefined() {
                                opts.no_ack = require_bool(v, "noAck must be a boolean")?;
                            }
                            Ok(())
                        }
                        "exclusive" => {
                            if !v.is_undefined() {
                                opts.exclusive = require_bool(v, "exclusive must be a boolean")?;
                            }
                            Ok(())
                        }
                        "arguments" => {
                            if !v.is_undefined() {
                                opts.arguments = parse_amqp_table(s, v)?;
                            }
                            Ok(())
                        }
                        _ => Err(BindingFailure::Type("unknown AMQP consume option")),
                    })?;
                }
                Ok((queue, opts))
            })();
            Ok(Self(res))
        }
    }

    struct AmqpAckNackInput(Result<(u64, bool, bool), BindingFailure>);
    impl<'a> FromV8<'a> for AmqpAckNackInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected ack/nack args"));
                };
                let dtag = require_u64_tag(
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                )?;
                let multiple = match arr.get_index(scope, 1) {
                    Some(v) if !v.is_undefined() => require_bool(v, "multiple must be a boolean")?,
                    _ => false,
                };
                let requeue = match arr.get_index(scope, 2) {
                    Some(v) if !v.is_undefined() => require_bool(v, "requeue must be a boolean")?,
                    _ => true,
                };
                Ok((dtag, multiple, requeue))
            })();
            Ok(Self(res))
        }
    }

    struct AmqpQosInput(Result<(u16, bool), BindingFailure>);
    impl<'a> FromV8<'a> for AmqpQosInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
                    return Err(BindingFailure::Type("expected qos args"));
                };
                let prefetch = require_u64_in_range(
                    arr.get_index(scope, 0)
                        .unwrap_or(v8::undefined(scope).into()),
                    0,
                    65535,
                    "prefetchCount must be an integer",
                    "prefetchCount must be between 0 and 65535",
                )? as u16;
                let global = match arr.get_index(scope, 1) {
                    Some(v) if !v.is_undefined() => require_bool(v, "global must be a boolean")?,
                    _ => false,
                };
                Ok((prefetch, global))
            })();
            Ok(Self(res))
        }
    }

    enum AmqpOpOutcome {
        Id(ResourceId),
        Unit,
        QueueOk(QueueDeclareOk),
        MessageCount(u32),
        Delivery(Option<Box<AmqpDelivery>>),
        ConsumeStarted {
            consumer_tag: String,
            consumer_rid: ResourceId,
        },
        Err(BindingFailure),
    }

    fn delivery_to_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        d: AmqpDelivery,
    ) -> Option<v8::Local<'s, v8::Object>> {
        let obj = v8::Object::new(scope);
        if let Some(tag) = d.consumer_tag {
            let s = v8::String::new(scope, &tag)?;
            set(scope, obj, "consumerTag", s.into());
        }
        if d.delivery_tag <= MAX_SAFE_INTEGER_I64 as u64 {
            set(
                scope,
                obj,
                "deliveryTag",
                v8::Number::new(scope, d.delivery_tag as f64).into(),
            );
        } else {
            let bi = v8::BigInt::new_from_u64(scope, d.delivery_tag);
            set(scope, obj, "deliveryTag", bi.into());
        }
        set(
            scope,
            obj,
            "redelivered",
            v8::Boolean::new(scope, d.redelivered).into(),
        );
        set(
            scope,
            obj,
            "exchange",
            v8::String::new(scope, &d.exchange)?.into(),
        );
        set(
            scope,
            obj,
            "routingKey",
            v8::String::new(scope, &d.routing_key)?.into(),
        );
        if let Some(mc) = d.message_count {
            set(
                scope,
                obj,
                "messageCount",
                v8::Number::new(scope, f64::from(mc)).into(),
            );
        }
        let props_obj = v8::Object::new(scope);
        if let Some(v) = d.properties.content_type {
            set(
                scope,
                props_obj,
                "contentType",
                v8::String::new(scope, &v)?.into(),
            );
        }
        if let Some(v) = d.properties.content_encoding {
            set(
                scope,
                props_obj,
                "contentEncoding",
                v8::String::new(scope, &v)?.into(),
            );
        }
        if let Some(hdrs) = d.properties.headers {
            let h_obj = v8::Object::new(scope);
            for (k, v) in hdrs {
                let jv = amqp_field_to_v8(scope, v)?;
                set(scope, h_obj, &k, jv);
            }
            set(scope, props_obj, "headers", h_obj.into());
        }
        if let Some(v) = d.properties.delivery_mode {
            set(
                scope,
                props_obj,
                "deliveryMode",
                v8::Number::new(scope, f64::from(v)).into(),
            );
        }
        if let Some(v) = d.properties.priority {
            set(
                scope,
                props_obj,
                "priority",
                v8::Number::new(scope, f64::from(v)).into(),
            );
        }
        if let Some(v) = d.properties.correlation_id {
            set(
                scope,
                props_obj,
                "correlationId",
                v8::String::new(scope, &v)?.into(),
            );
        }
        if let Some(v) = d.properties.reply_to {
            set(
                scope,
                props_obj,
                "replyTo",
                v8::String::new(scope, &v)?.into(),
            );
        }
        if let Some(v) = d.properties.expiration {
            set(
                scope,
                props_obj,
                "expiration",
                v8::String::new(scope, &v)?.into(),
            );
        }
        if let Some(v) = d.properties.message_id {
            set(
                scope,
                props_obj,
                "messageId",
                v8::String::new(scope, &v)?.into(),
            );
        }
        if let Some(v) = d.properties.timestamp {
            set(
                scope,
                props_obj,
                "timestamp",
                v8::Number::new(scope, v as f64).into(),
            );
        }
        if let Some(v) = d.properties.kind {
            set(scope, props_obj, "type", v8::String::new(scope, &v)?.into());
        }
        if let Some(v) = d.properties.user_id {
            set(
                scope,
                props_obj,
                "userId",
                v8::String::new(scope, &v)?.into(),
            );
        }
        if let Some(v) = d.properties.app_id {
            set(
                scope,
                props_obj,
                "appId",
                v8::String::new(scope, &v)?.into(),
            );
        }
        if let Some(v) = d.properties.cluster_id {
            set(
                scope,
                props_obj,
                "clusterId",
                v8::String::new(scope, &v)?.into(),
            );
        }
        set(scope, obj, "properties", props_obj.into());
        let content = bytes_to_v8(scope, d.content)?;
        set(scope, obj, "content", content.into());
        Some(obj)
    }

    impl<'a> ToV8<'a> for AmqpOpOutcome {
        type Error = JsErrorBox;

        fn to_v8<'i>(
            self,
            scope: &mut v8::PinScope<'a, 'i>,
        ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
            let object = response(scope);
            match self {
                Self::Id(rid) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(
                        scope,
                        object,
                        "id",
                        v8::Number::new(scope, f64::from(rid)).into(),
                    );
                }
                Self::Unit => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                }
                Self::QueueOk(ok) => {
                    let v = v8::Object::new(scope);
                    if let Some(q) = v8::String::new(scope, &ok.queue) {
                        set(scope, v, "queue", q.into());
                    }
                    set(
                        scope,
                        v,
                        "messageCount",
                        v8::Number::new(scope, f64::from(ok.message_count)).into(),
                    );
                    set(
                        scope,
                        v,
                        "consumerCount",
                        v8::Number::new(scope, f64::from(ok.consumer_count)).into(),
                    );
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", v.into());
                }
                Self::MessageCount(n) => {
                    let v = v8::Object::new(scope);
                    set(
                        scope,
                        v,
                        "messageCount",
                        v8::Number::new(scope, f64::from(n)).into(),
                    );
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", v.into());
                }
                Self::Delivery(opt) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    match opt {
                        Some(d) => {
                            if let Some(js) = delivery_to_v8(scope, *d) {
                                set(scope, object, "value", js.into());
                            }
                        }
                        None => set(scope, object, "value", v8::null(scope).into()),
                    }
                }
                Self::ConsumeStarted {
                    consumer_tag,
                    consumer_rid,
                } => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    if let Some(s) = v8::String::new(scope, &consumer_tag) {
                        set(scope, object, "consumerTag", s.into());
                    }
                    set(
                        scope,
                        object,
                        "consumerRid",
                        v8::Number::new(scope, f64::from(consumer_rid)).into(),
                    );
                }
                Self::Err(err) => set_failure(scope, object, "AmqpError", err),
            }
            Ok(object.into())
        }
    }

    fn get_amqp_conn(
        state: &Rc<RefCell<OpState>>,
        rid: ResourceId,
    ) -> Result<AmqpConnection, BindingFailure> {
        state
            .borrow()
            .resource_table
            .get::<AmqpConnResource>(rid)
            .map(|r| r.conn.clone())
            .map_err(|_| {
                BindingFailure::core_static("VAEL_AMQP", "CLOSED", "AMQP connection is closed")
            })
    }

    fn get_amqp_channel(
        state: &Rc<RefCell<OpState>>,
        rid: ResourceId,
    ) -> Result<AmqpChannel, BindingFailure> {
        state
            .borrow()
            .resource_table
            .get::<AmqpChannelResource>(rid)
            .map(|r| r.channel.clone())
            .map_err(|_| {
                BindingFailure::core_static("VAEL_AMQP", "CLOSED", "AMQP channel is closed")
            })
    }

    #[op2]
    async fn op_vael_amqp_connect(
        state: Rc<RefCell<OpState>>,
        #[scoped] config: AmqpConnectInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let cfg = match config.0 {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let counts = get_counts(&state);
        if !try_reserve_handle(&counts.amqp_conns, MAX_OPEN_AMQP_CONNS) {
            return AmqpOpOutcome::Err(BindingFailure::core_static(
                "VAEL_AMQP",
                "LIMIT",
                "maximum open AMQP connections per isolate reached",
            ));
        }
        match AmqpConnection::connect(cfg).await {
            Ok(conn) => {
                let rid = state
                    .borrow_mut()
                    .resource_table
                    .add(AmqpConnResource { conn, counts });
                AmqpOpOutcome::Id(rid)
            }
            Err(e) => {
                counts.amqp_conns.fetch_sub(1, Ordering::AcqRel);
                AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e))
            }
        }
    }

    #[op2]
    async fn op_vael_amqp_create_channel(
        state: Rc<RefCell<OpState>>,
        #[smi] conn_rid: ResourceId,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let conn = match get_amqp_conn(&state, conn_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let counts = get_counts(&state);
        if !try_reserve_handle(&counts.amqp_channels, MAX_OPEN_AMQP_CHANNELS) {
            return AmqpOpOutcome::Err(BindingFailure::core_static(
                "VAEL_AMQP",
                "LIMIT",
                "maximum open AMQP channels per isolate reached",
            ));
        }
        match conn.create_channel().await {
            Ok(channel) => {
                let rid = state
                    .borrow_mut()
                    .resource_table
                    .add(AmqpChannelResource { channel, counts });
                AmqpOpOutcome::Id(rid)
            }
            Err(e) => {
                counts.amqp_channels.fetch_sub(1, Ordering::AcqRel);
                AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e))
            }
        }
    }

    #[op2]
    async fn op_vael_amqp_declare_exchange(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpDeclareExchangeInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (name, kind, opts) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.declare_exchange(&name, &kind, opts).await {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_delete_exchange(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpDeleteExchangeInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (name, if_unused, nowait) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.delete_exchange(&name, if_unused, nowait).await {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_declare_queue(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpDeclareQueueInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (name, opts) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.declare_queue(&name, opts).await {
            Ok(ok) => AmqpOpOutcome::QueueOk(ok),
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_delete_queue(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpDeleteQueueInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (name, if_unused, if_empty, nowait) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.delete_queue(&name, if_unused, if_empty, nowait).await {
            Ok(n) => AmqpOpOutcome::MessageCount(n),
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_bind_queue(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpBindInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (q, ex, rk, args) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.bind_queue(&q, &ex, &rk, &args).await {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_publish(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpPublishInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (ex, rk, content, mandatory, immediate, props) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch
            .publish(&ex, &rk, &content, mandatory, immediate, props)
            .await
        {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_get(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpGetInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (queue, no_ack) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.get(&queue, no_ack).await {
            Ok(d) => AmqpOpOutcome::Delivery(d.map(Box::new)),
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_consume(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpConsumeInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (queue, opts) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.consume(&queue, opts).await {
            Ok((consumer_tag, consumer)) => {
                let consumer_rid = state.borrow_mut().resource_table.add(AmqpConsumerResource {
                    consumer: Arc::new(consumer),
                });
                AmqpOpOutcome::ConsumeStarted {
                    consumer_tag,
                    consumer_rid,
                }
            }
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_consume_next(
        state: Rc<RefCell<OpState>>,
        #[smi] consumer_rid: ResourceId,
    ) -> AmqpOpOutcome {
        let consumer = match state
            .borrow()
            .resource_table
            .get::<AmqpConsumerResource>(consumer_rid)
        {
            Ok(r) => r.consumer.clone(),
            Err(_) => return AmqpOpOutcome::Delivery(None),
        };
        AmqpOpOutcome::Delivery(consumer.next().await.map(Box::new))
    }

    #[op2(fast)]
    fn op_vael_amqp_consumer_close(state: &mut OpState, #[smi] consumer_rid: ResourceId) {
        let _ = state
            .resource_table
            .take::<AmqpConsumerResource>(consumer_rid);
    }

    #[op2]
    async fn op_vael_amqp_cancel(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] consumer_tag: BoundedString<255>,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let consumer_tag = match consumer_tag.0 {
            Ok(s) => s,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.cancel(&consumer_tag).await {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_ack(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpAckNackInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (dtag, multiple, _) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.ack(dtag, multiple).await {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_nack(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpAckNackInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (dtag, multiple, requeue) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.nack(dtag, multiple, requeue).await {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_qos(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[scoped] input: AmqpQosInput,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let (prefetch, global) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.qos(prefetch, global).await {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_channel_close(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
    ) -> AmqpOpOutcome {
        let taken = state
            .borrow_mut()
            .resource_table
            .take::<AmqpChannelResource>(ch_rid)
            .ok();
        if let Some(res) = taken {
            let _ = res.channel.close().await;
        }
        AmqpOpOutcome::Unit
    }

    #[op2]
    async fn op_vael_amqp_conn_close(
        state: Rc<RefCell<OpState>>,
        #[smi] conn_rid: ResourceId,
    ) -> AmqpOpOutcome {
        let taken = state
            .borrow_mut()
            .resource_table
            .take::<AmqpConnResource>(conn_rid)
            .ok();
        if let Some(res) = taken {
            let _ = res.conn.close().await;
        }
        AmqpOpOutcome::Unit
    }

    deno_core::extension!(
        vaeljs_amqp,
        ops = [
            op_vael_amqp_connect,
            op_vael_amqp_create_channel,
            op_vael_amqp_declare_exchange,
            op_vael_amqp_delete_exchange,
            op_vael_amqp_declare_queue,
            op_vael_amqp_delete_queue,
            op_vael_amqp_bind_queue,
            op_vael_amqp_publish,
            op_vael_amqp_get,
            op_vael_amqp_consume,
            op_vael_amqp_consume_next,
            op_vael_amqp_consumer_close,
            op_vael_amqp_cancel,
            op_vael_amqp_ack,
            op_vael_amqp_nack,
            op_vael_amqp_qos,
            op_vael_amqp_channel_close,
            op_vael_amqp_conn_close,
        ],
        docs = "Opt-in async AMQP 0-9-1 host ops for `vael:amqp`."
    );
}

#[cfg(feature = "vael-amqp")]
pub(crate) use amqp_ops::vaeljs_amqp;

#[cfg(feature = "vael-amqp")]
pub(crate) const AMQP_IMPL_SOURCE: &str = r#"const amqp = (() => {
    const ops = Deno.core.ops;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const asyncDispose = typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null;
    class AmqpError extends Error {
        constructor(code, message) {
            super(message);
            defineProperty(this, "name", { __proto__: null, value: "AmqpError", writable: true, enumerable: false, configurable: true });
            defineProperty(this, "code", { __proto__: null, value: code, writable: true, enumerable: true, configurable: true });
        }
    }
    function unwrap(res) {
        if (res && res.ok) return res.value;
        if (res && res.name === "TypeError") throw new TypeError(res.message);
        if (res && res.name === "RangeError") throw new RangeError(res.message);
        throw new AmqpError(res ? res.code : "VAEL_AMQP_IO", res ? res.message : "AMQP operation failed");
    }
    function attachDispose(obj, fn) {
        if (asyncDispose !== null) {
            defineProperty(obj, asyncDispose, { __proto__: null, value: fn, enumerable: false, writable: false, configurable: false });
        }
        return freeze(obj);
    }
    async function connect(options) {
        const res = await ops.op_vael_amqp_connect(options);
        if (!res || !res.ok) unwrap(res);
        const connRid = res.id;
        let connClosed = false;
        const openChannels = new Set();
        function ensureConnOpen() {
            if (connClosed) throw new AmqpError("VAEL_AMQP_CLOSED", "AMQP connection is closed");
        }
        async function createChannel() {
            ensureConnOpen();
            const chRes = await ops.op_vael_amqp_create_channel(connRid);
            if (!chRes || !chRes.ok) unwrap(chRes);
            const chRid = chRes.id;
            let chClosed = false;
            const consumerLoops = new Map();
            function ensureChOpen() {
                if (chClosed || connClosed) throw new AmqpError("VAEL_AMQP_CLOSED", "AMQP channel is closed");
            }
            async function declareExchange(name, type, opts) {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_declare_exchange(chRid, [name, type, opts]));
            }
            async function deleteExchange(name, opts) {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_delete_exchange(chRid, [name, opts]));
            }
            async function declareQueue(name, opts) {
                ensureChOpen();
                return unwrap(await ops.op_vael_amqp_declare_queue(chRid, [name, opts]));
            }
            async function deleteQueue(name, opts) {
                ensureChOpen();
                return unwrap(await ops.op_vael_amqp_delete_queue(chRid, [name, opts]));
            }
            async function bindQueue(queue, exchange, routingKey, args) {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_bind_queue(chRid, [queue, exchange, routingKey, args]));
            }
            async function publish(exchange, routingKey, content, opts) {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_publish(chRid, [exchange, routingKey, content, opts]));
            }
            async function get(queue, opts) {
                ensureChOpen();
                return unwrap(await ops.op_vael_amqp_get(chRid, [queue, opts]));
            }
            async function consume(queue, onMessage, opts) {
                ensureChOpen();
                if (typeof onMessage !== "function") throw new TypeError("onMessage must be a function");
                const cRes = await ops.op_vael_amqp_consume(chRid, [queue, opts]);
                if (!cRes || !cRes.ok) unwrap(cRes);
                const tag = cRes.consumerTag;
                const cRid = cRes.consumerRid;
                const pump = (async () => {
                    try {
                        while (!chClosed && !connClosed) {
                            const nextRes = await ops.op_vael_amqp_consume_next(cRid);
                            if (!nextRes || !nextRes.ok || nextRes.value === null) break;
                            await onMessage(nextRes.value);
                        }
                    } finally {
                        consumerLoops.delete(tag);
                        ops.op_vael_amqp_consumer_close(cRid);
                    }
                })();
                consumerLoops.set(tag, { cRid, pump });
                return tag;
            }
            async function cancel(consumerTag) {
                ensureChOpen();
                if (typeof consumerTag !== "string") throw new TypeError("consumerTag must be a string");
                unwrap(await ops.op_vael_amqp_cancel(chRid, consumerTag));
                const entry = consumerLoops.get(consumerTag);
                if (entry) {
                    ops.op_vael_amqp_consumer_close(entry.cRid);
                    await entry.pump;
                }
            }
            async function ack(deliveryTag, multiple) {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_ack(chRid, [deliveryTag, multiple]));
            }
            async function nack(deliveryTag, multiple, requeue) {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_nack(chRid, [deliveryTag, multiple, requeue]));
            }
            async function qos(prefetchCount, global) {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_qos(chRid, [prefetchCount, global]));
            }
            async function closeChannel() {
                if (chClosed) return;
                chClosed = true;
                openChannels.delete(closeChannel);
                const loops = Array.from(consumerLoops.values());
                for (const entry of loops) ops.op_vael_amqp_consumer_close(entry.cRid);
                await ops.op_vael_amqp_channel_close(chRid);
                await Promise.allSettled(loops.map((e) => e.pump));
            }
            openChannels.add(closeChannel);
            return attachDispose({
                declareExchange, deleteExchange, declareQueue, deleteQueue, bindQueue,
                publish, get, consume, cancel, ack, nack, qos, close: closeChannel,
            }, closeChannel);
        }
        async function close() {
            if (connClosed) return;
            connClosed = true;
            const chs = Array.from(openChannels);
            openChannels.clear();
            await Promise.allSettled(chs.map((fn) => fn()));
            await ops.op_vael_amqp_conn_close(connRid);
        }
        return attachDispose({ createChannel, close }, close);
    }
    return freeze({ AmqpError, connect });
})();"#;
