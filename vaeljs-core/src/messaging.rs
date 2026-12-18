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
use vaeljs_messaging_core::{
    MAX_FRAME_BYTES, MAX_HOST_BYTES, MessagingError, TlsClientOptions, Zeroizing,
};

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
#[allow(dead_code)]
const MAX_OPEN_AMQP_CONSUMERS: usize = 256;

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
    #[cfg(feature = "vael-amqp")]
    amqp_consumers: AtomicUsize,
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

/// Index key for `create_data_property` (never `set_index`, which can
/// invoke inherited `Array.prototype` setters on polluted prototypes).
fn idx_key<'s>(scope: &v8::PinScope<'s, '_>, idx: u32) -> v8::Local<'s, v8::Name> {
    match v8::String::new(scope, &idx.to_string()) {
        Some(s) => s.into(),
        None => v8::String::new(scope, "").expect("empty string").into(),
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

/// Reads array elements through own data-property descriptors only,
/// rejecting Proxies, accessors, holes, and non-enumerable indices.
/// The length is captured once before any element is read.
fn read_array_own<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    max_len: usize,
) -> Result<Vec<v8::Local<'s, v8::Value>>, BindingFailure> {
    if value.is_proxy() || !value.is_array() {
        return Err(BindingFailure::Type("expected a plain array"));
    }
    let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else {
        return Err(BindingFailure::Type("expected a plain array"));
    };
    let len = arr.length() as usize;
    if len > max_len {
        return Err(BindingFailure::Range("array exceeds maximum length"));
    }
    let mut out = Vec::with_capacity(len.min(128));
    for i in 0..len {
        let Some(key_str) = v8::String::new(scope, &i.to_string()) else {
            return Err(BindingFailure::Type("invalid array index"));
        };
        let key: v8::Local<'s, v8::Name> = key_str.into();
        let Some(desc_value) = arr.get_own_property_descriptor(scope, key) else {
            return Err(BindingFailure::Type(
                "sparse arrays are not supported (missing element)",
            ));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(desc_value) else {
            return Err(BindingFailure::Type("invalid array element descriptor"));
        };
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(BindingFailure::Type(
                "accessor array elements are not supported",
            ));
        }
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err(BindingFailure::Type(
                "non-enumerable array elements are not supported",
            ));
        }
        let Some(elem) = own_descriptor_field(scope, descriptor, "value")? else {
            return Err(BindingFailure::Type("missing array element value"));
        };
        out.push(elem);
    }
    if arr.length() as usize != len {
        return Err(BindingFailure::Range("array length changed during read"));
    }
    Ok(out)
}

#[cfg(any(feature = "vael-redis", feature = "vael-amqp"))]
type UrlAuthorityParts = (Option<String>, Option<String>, String, Option<u16>);

/// Percent-decodes a URL userinfo/path component (no `+` handling: `+` is
/// literal in userinfo). Fails on malformed escapes or decoded NUL/controls.
#[cfg(any(feature = "vael-redis", feature = "vael-amqp"))]
fn percent_decode(input: &str) -> Result<String, BindingFailure> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(BindingFailure::Type("invalid percent-encoding in URL"));
            }
            let hex = |b: u8| -> Result<u8, BindingFailure> {
                match b {
                    b'0'..=b'9' => Ok(b - b'0'),
                    b'a'..=b'f' => Ok(b - b'a' + 10),
                    b'A'..=b'F' => Ok(b - b'A' + 10),
                    _ => Err(BindingFailure::Type("invalid percent-encoding in URL")),
                }
            };
            out.push((hex(bytes[i + 1])? << 4) | hex(bytes[i + 2])?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    if out.iter().any(|b| *b == 0 || (*b).is_ascii_control()) {
        return Err(BindingFailure::Type(
            "URL component contains invalid characters",
        ));
    }
    String::from_utf8(out).map_err(|_| BindingFailure::Type("URL component is not valid UTF-8"))
}

/// Splits `userinfo@hostport` and `host:port` (bracketed IPv6 supported).
#[cfg(any(feature = "vael-redis", feature = "vael-amqp"))]
fn split_url_authority(authority: &str) -> Result<UrlAuthorityParts, BindingFailure> {
    let (userinfo, hostport) = match authority.rfind('@') {
        Some(idx) => (Some(&authority[..idx]), &authority[idx + 1..]),
        None => (None, authority),
    };
    let (user, pass) = match userinfo {
        Some(ui) => match ui.find(':') {
            Some(c) => {
                let u = percent_decode(&ui[..c])?;
                let pw = percent_decode(&ui[c + 1..])?;
                (if u.is_empty() { None } else { Some(u) }, Some(pw))
            }
            None => {
                let u = percent_decode(ui)?;
                (if u.is_empty() { None } else { Some(u) }, None)
            }
        },
        None => (None, None),
    };
    // Return pass separately via a thread-local-free trick: encode as Option
    // in the tuple's second slot is (user, pass) already; see caller.
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        let Some(close) = rest.find(']') else {
            return Err(BindingFailure::Type("invalid bracketed host in URL"));
        };
        let h = &rest[..close];
        let tail = &rest[close + 1..];
        let p = if tail.is_empty() {
            None
        } else if let Some(digits) = tail.strip_prefix(':') {
            Some(
                digits
                    .parse::<u16>()
                    .map_err(|_| BindingFailure::Type("invalid port in URL"))?,
            )
        } else {
            return Err(BindingFailure::Type("invalid hostport in URL"));
        };
        (h.to_owned(), p)
    } else if let Some(colon) = hostport.rfind(':') {
        let (h, digits) = (&hostport[..colon], &hostport[colon + 1..]);
        // A bare IPv6 literal has several colons; only treat the last segment
        // as a port when the remainder parses and host stays non-empty.
        match digits.parse::<u16>() {
            Ok(p)
                if !h.is_empty()
                    && !digits.is_empty()
                    && digits.bytes().all(|b| b.is_ascii_digit()) =>
            {
                (h.to_owned(), Some(p))
            }
            _ => (hostport.to_owned(), None),
        }
    } else {
        (hostport.to_owned(), None)
    };
    if host.is_empty() {
        return Err(BindingFailure::Type("URL requires a host"));
    }
    Ok((user, pass, host, port))
}

/// Reads one TLS blob option (PEM string or DER bytes).
fn parse_tls_blob(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Vec<u8>, BindingFailure> {
    read_payload_bytes(scope, value, 1024 * 1024)
}

/// Handles the shared TLS option keys. Returns `Ok(true)` when handled.
fn apply_tls_option(
    scope: &v8::PinScope<'_, '_>,
    opts: &mut TlsClientOptions,
    key: &str,
    value: v8::Local<'_, v8::Value>,
) -> Result<bool, BindingFailure> {
    match key {
        "ca" | "caCerts" => {
            if value.is_undefined() {
                return Ok(true);
            }
            if value.is_array() {
                let items = read_array_own(scope, value, MAX_TLS_CA_CERTS_COUNT)?;
                for item in items {
                    opts.ca_certs.push(parse_tls_blob(scope, item)?);
                }
            } else {
                opts.ca_certs.push(parse_tls_blob(scope, value)?);
            }
            Ok(true)
        }
        "cert" | "clientCert" => {
            if !value.is_undefined() {
                opts.client_cert = Some(parse_tls_blob(scope, value)?);
            }
            Ok(true)
        }
        "key" | "clientKey" => {
            if !value.is_undefined() {
                opts.client_key = Some(Zeroizing::new(parse_tls_blob(scope, value)?));
            }
            Ok(true)
        }
        "serverName" | "tlsServerName" => {
            opts.server_name =
                optional_string(scope, value, MAX_HOST_BYTES, "serverName must be a string")?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

const MAX_TLS_CA_CERTS_COUNT: usize = 8;

#[cfg(feature = "vael-redis")]
fn js_map_new<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Object>> {
    // Native V8 Map: never consult the (pollutable) global `Map`.
    Some(v8::Map::new(scope).into())
}

#[cfg(feature = "vael-redis")]
fn js_map_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    map: v8::Local<'s, v8::Object>,
    key: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> bool {
    // Native V8 Map.prototype set via the typed handle: never call a
    // live `.set` property that user code could have replaced.
    let Ok(native) = v8::Local::<v8::Map>::try_from(map) else {
        return false;
    };
    native.set(scope, key, value).is_some()
}

#[cfg(feature = "vael-nats")]
struct JsonBudget {
    nodes: usize,
    bytes: usize,
}

#[cfg(feature = "vael-nats")]
fn v8_to_json_value(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    depth: usize,
) -> Result<serde_json::Value, BindingFailure> {
    let mut budget = JsonBudget {
        nodes: 8192,
        bytes: 4 * 1024 * 1024,
    };
    v8_to_json_budgeted(scope, value, depth, &mut budget)
}

#[cfg(feature = "vael-nats")]
fn v8_to_json_budgeted(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    depth: usize,
    budget: &mut JsonBudget,
) -> Result<serde_json::Value, BindingFailure> {
    if depth > 16 {
        return Err(BindingFailure::Range(
            "configuration object exceeds maximum nesting depth",
        ));
    }
    // Cumulative node budget across the whole traversal: aliased/DAG
    // objects cannot amplify memory past this cap.
    budget.nodes = budget.nodes.checked_sub(1).ok_or(BindingFailure::Range(
        "configuration object exceeds cumulative size limit",
    ))?;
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
        let copied = copy_v8_string(scope, s, 64 * 1024)?;
        budget.bytes = budget
            .bytes
            .checked_sub(copied.len())
            .ok_or(BindingFailure::Range(
                "configuration object exceeds cumulative size limit",
            ))?;
        return Ok(serde_json::Value::String(copied));
    }
    if value.is_array() {
        let elems = read_array_own(scope, value, 4096)?;
        let mut items = Vec::with_capacity(elems.len());
        for elem in elems {
            items.push(v8_to_json_budgeted(scope, elem, depth + 1, budget)?);
        }
        return Ok(serde_json::Value::Array(items));
    }
    // Reject Proxies BEFORE any own-key enumeration (a Proxy trap must
    // never be invoked by the config parser).
    if value.is_proxy() {
        return Err(BindingFailure::Type(
            "configuration object must be a plain object",
        ));
    }
    // Cap the key count BEFORE iterating members: an object whose own-key
    // count alone exceeds the remaining node budget is rejected outright.
    if let Ok(object) = v8::Local::<v8::Object>::try_from(value) {
        let args = v8::GetPropertyNamesArgs {
            mode: v8::KeyCollectionMode::OwnOnly,
            property_filter: v8::PropertyFilter::ALL_PROPERTIES,
            index_filter: v8::IndexFilter::IncludeIndices,
            key_conversion: v8::KeyConversionMode::ConvertToString,
        };
        if let Some(names) = object.get_own_property_names(scope, args)
            && names.length() as usize > budget.nodes
        {
            return Err(BindingFailure::Range(
                "configuration object exceeds cumulative size limit",
            ));
        }
    }
    let mut map = serde_json::Map::new();
    parse_plain_object(scope, value, |s, k, v| {
        // Charge one node for EVERY own key, including undefined fields
        // (which are skipped below without recursing).
        budget.nodes = budget.nodes.checked_sub(1).ok_or(BindingFailure::Range(
            "configuration object exceeds cumulative size limit",
        ))?;
        if !v.is_undefined() {
            budget.bytes = budget
                .bytes
                .checked_sub(k.len())
                .ok_or(BindingFailure::Range(
                    "configuration object exceeds cumulative size limit",
                ))?;
            map.insert(k.to_owned(), v8_to_json_budgeted(s, v, depth + 1, budget)?);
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
                out.create_data_property(scope, idx_key(scope, i as u32), v);
            }
            Some(out.into())
        }
        serde_json::Value::Object(obj) => {
            let out = response(scope);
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
/// The private, unforgeable Redis error-envelope marker symbol for this
/// isolate/context. Created once with `v8::Symbol::new` (never registered
/// in the global `Symbol.for` registry) and stored in a V8 private slot on
/// the global object, which JS cannot read or forge. The JS facade
/// captures the same instance at bootstrap via a transient global that the
/// bootstrap deletes immediately after evaluation.
#[cfg(feature = "vael-redis")]
pub(crate) fn redis_error_symbol<'s>(
    scope: &mut v8::PinScope<'s, '_>,
) -> Option<v8::Local<'s, v8::Symbol>> {
    let global = scope.get_current_context().global(scope);
    let key_str = v8::String::new(scope, "vaeljs.redisErrorSymbol")?;
    let key = v8::Private::for_api(scope, Some(key_str));
    if let Some(existing) = global.get_private(scope, key)
        && let Ok(sym) = v8::Local::<v8::Symbol>::try_from(existing)
    {
        return Some(sym);
    }
    let sym = v8::Symbol::new(scope, None);
    global.set_private(scope, key, sym.into());
    Some(sym)
}

/// Hands the private Redis error-envelope symbol to JS exactly ONCE
/// (called at bootstrap inside `vael.js`, before user code runs, and
/// stored only in the frozen `vaelEnv` bag). Every later call returns
/// `None`, and `globalThis` is never read or written.
#[cfg(feature = "vael-redis")]
pub(crate) fn redis_error_symbol_take_once<'s>(
    scope: &mut v8::PinScope<'s, '_>,
) -> Option<v8::Local<'s, v8::Symbol>> {
    let global = scope.get_current_context().global(scope);
    let taken_key_str = v8::String::new(scope, "vaeljs.redisErrorSymbolTaken")?;
    let taken_key = v8::Private::for_api(scope, Some(taken_key_str));
    if let Some(existing) = global.get_private(scope, taken_key)
        && existing.is_true()
    {
        return None;
    }
    let sym = redis_error_symbol(scope)?;
    global.set_private(scope, taken_key, v8::Boolean::new(scope, true).into());
    Some(sym)
}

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
            if value.is_string() {
                Ok(Self(parse_redis_url(scope, value)))
            } else {
                Ok(Self(parse_redis_config(scope, value)))
            }
        }
    }

    fn parse_redis_url(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<RedisConfig, BindingFailure> {
        let url = required_string(scope, value, 4096, "connect URL must be a string")?;
        let (scheme, rest) = url
            .split_once("://")
            .ok_or(BindingFailure::Type("invalid Redis URL"))?;
        let tls = match scheme {
            "redis" => false,
            "rediss" => true,
            _ => {
                return Err(BindingFailure::Type(
                    "Redis URL scheme must be redis or rediss",
                ));
            }
        };
        if rest.contains('?') || rest.contains('#') {
            return Err(BindingFailure::Type(
                "Redis URL must not contain query or fragment",
            ));
        }
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (user, pass, host, port) = split_url_authority(authority)?;
        let db: u16 = if path.is_empty() || path == "/" {
            0
        } else {
            let digits = path.strip_prefix('/').unwrap_or(path);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(BindingFailure::Type("invalid Redis URL database"));
            }
            digits
                .parse::<u16>()
                .map_err(|_| BindingFailure::Type("invalid Redis URL database"))?
        };
        Ok(RedisConfig {
            host,
            port: port.unwrap_or(if tls {
                vaeljs_messaging_core::redis::DEFAULT_REDIS_TLS_PORT
            } else {
                DEFAULT_REDIS_PORT
            }),
            username: user,
            password: pass.map(Zeroizing::new),
            db,
            tls,
            ..Default::default()
        })
    }

    fn parse_redis_config(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<RedisConfig, BindingFailure> {
        let mut cfg = RedisConfig::default();
        let mut has_host = false;
        let mut explicit_port: Option<u16> = None;
        let mut alias_user: Option<String> = None;
        let mut alias_pass: Option<Zeroizing<String>> = None;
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
            "user" => {
                alias_user = optional_string(s, val, 1024, "user must be a string")?;
                Ok(())
            }
            "pass" => {
                if !val.is_undefined() {
                    alias_pass = Some(copy_v8_secret_string(s, val, 16 * 1024)?);
                }
                Ok(())
            }
            "signal" => {
                // AbortSignal is consumed by the JS wrapper (raced against
                // the connect promise); the host op deliberately ignores it.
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
            "clientName" => {
                cfg.client_name = optional_string(s, val, 1024, "clientName must be a string")?;
                Ok(())
            }
            other => {
                if apply_tls_option(s, &mut cfg.tls_options, other, val)? {
                    Ok(())
                } else {
                    Err(BindingFailure::Type("unknown Redis connect option"))
                }
            }
        })?;
        if !has_host {
            return Err(BindingFailure::Type("Redis connect requires options.host"));
        }
        if cfg.username.is_none() {
            cfg.username = alias_user;
        }
        if cfg.password.is_none() {
            cfg.password = alias_pass;
        }
        cfg.port = explicit_port.unwrap_or(if cfg.tls {
            vaeljs_messaging_core::redis::DEFAULT_REDIS_TLS_PORT
        } else {
            DEFAULT_REDIS_PORT
        });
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

    fn redis_arg_len_hint(scope: &v8::PinScope<'_, '_>, val: v8::Local<'_, v8::Value>) -> usize {
        if let Ok(st) = v8::Local::<v8::String>::try_from(val) {
            return st.utf8_length(scope);
        }
        if let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(val) {
            return view.byte_length();
        }
        32
    }

    fn parse_redis_args_array_inner(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
        total: &mut usize,
    ) -> Result<Vec<Vec<u8>>, BindingFailure> {
        let items = read_array_own(scope, value, MAX_COLLECTION_LEN)?;
        if items.is_empty() {
            return Err(BindingFailure::Range("invalid Redis argument count"));
        }
        let mut out = Vec::with_capacity(items.len().min(64));
        for item in items {
            // Cumulative byte budget enforced before copying each argument,
            // so a repeated 16 MiB string cannot amplify native memory.
            let est = redis_arg_len_hint(scope, item).saturating_add(24);
            *total = total
                .checked_add(est)
                .ok_or(BindingFailure::Range("Redis argument size overflow"))?;
            if *total > MAX_FRAME_BYTES {
                return Err(BindingFailure::Range(
                    "Redis command exceeds cumulative 16 MiB frame budget",
                ));
            }
            out.push(parse_redis_arg(scope, item)?);
        }
        Ok(out)
    }

    fn parse_redis_args_array(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<Vec<Vec<u8>>, BindingFailure> {
        let mut total = 0usize;
        parse_redis_args_array_inner(scope, value, &mut total)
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
        let items = read_array_own(scope, value, 10_000)?;
        let mut total = 0usize;
        let mut cmds = Vec::with_capacity(items.len().min(128));
        for item in items {
            cmds.push(parse_redis_args_array_inner(scope, item, &mut total)?);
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
        let items = match read_array_own(scope, value, 1024) {
            Ok(v) => v,
            Err(e @ BindingFailure::Range(_)) => return Err(e),
            Err(_) => {
                return Err(BindingFailure::Type(
                    "channels must be a string or string array",
                ));
            }
        };
        if items.is_empty() {
            return Err(BindingFailure::Range(
                "channels array must have 1 to 1024 items",
            ));
        }
        let mut out = Vec::with_capacity(items.len());
        for item in items {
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
                let items = read_array_own(scope, value, 3)?;
                if items.len() != 3 {
                    return Err(BindingFailure::Type("expected lrange args"));
                }
                let key = items[0];
                let start = items[1];
                let stop = items[2];
                let k = parse_redis_arg(scope, key)?;
                let s = require_i64(start, "start must be an integer")?;
                let e = require_i64(stop, "stop must be an integer")?;
                Ok((k, s, e))
            })();
            Ok(Self(res))
        }
    }

    type RedisExpireArgs = (Vec<u8>, u64, Vec<Vec<u8>>);
    struct RedisExpireInput(Result<RedisExpireArgs, BindingFailure>);

    impl<'a> FromV8<'a> for RedisExpireInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            let res = (|| {
                let items = read_array_own(scope, value, 4)?;
                if items.len() < 2 {
                    return Err(BindingFailure::Type("expected expire args"));
                }
                let key = items[0];
                let secs = items[1];
                let mut flags: Vec<Vec<u8>> = Vec::new();
                if items.len() > 2 {
                    let flag_items = read_array_own(scope, items[2], 4)?;
                    for f in flag_items {
                        let name = required_string(scope, f, 16, "expire flag must be a string")?;
                        let upper = name.to_ascii_uppercase();
                        if !matches!(upper.as_str(), "NX" | "XX" | "GT" | "LT") {
                            return Err(BindingFailure::Type("unknown expire flag"));
                        }
                        flags.push(upper.into_bytes());
                    }
                    let has = |n: &[u8]| flags.iter().any(|f| f == n);
                    if (has(b"NX") && has(b"XX")) || (has(b"GT") && has(b"LT")) {
                        return Err(BindingFailure::Type("conflicting expire flags"));
                    }
                }
                let _ = flags.len();
                let k = parse_redis_arg(scope, key)?;
                let s = require_u64_in_range(
                    secs,
                    0,
                    MAX_SAFE_INTEGER_I64 as u64,
                    "seconds must be an integer",
                    "seconds must be a non-negative safe integer",
                )?;
                Ok((k, s, flags))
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

    fn resp_error_envelope<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        err: MessagingError,
    ) -> v8::Local<'s, v8::Object> {
        let obj = response(scope);
        // Unforgeable marker: the private per-isolate symbol (never in the
        // Symbol.for registry). Broker RESP data can only produce string
        // keys, and JS code cannot obtain this symbol, so neither can
        // impersonate this envelope.
        if let Some(sym) = super::redis_error_symbol(scope) {
            obj.create_data_property(scope, sym.into(), v8::Boolean::new(scope, true).into());
        }
        let code_str = format!("VAEL_REDIS_{}", err.kind().as_suffix());
        if let Some(c) = v8::String::new(scope, &code_str) {
            set(scope, obj, "code", c.into());
        }
        if let Some(m) = v8::String::new(scope, &err.to_string()) {
            set(scope, obj, "message", m.into());
        }
        obj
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
                Some(resp_error_envelope(scope, sanitize_redis_error(&s)).into())
            }
            RespValue::BulkError(b) => {
                if !error_as_value {
                    return None;
                }
                let err = sanitize_redis_error(&String::from_utf8_lossy(&b));
                Some(resp_error_envelope(scope, err).into())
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
            RespValue::BigNumber(s) => {
                // Render as bigint when it fits in 64 bits; keep the exact
                // string only for arbitrary-precision values beyond u64/i64.
                if let Ok(i) = s.parse::<i64>() {
                    Some(v8::BigInt::new_from_i64(scope, i).into())
                } else if let Ok(u) = s.parse::<u64>() {
                    Some(v8::BigInt::new_from_u64(scope, u).into())
                } else {
                    v8::String::new(scope, &s).map(Into::into)
                }
            }
            RespValue::Array(items) | RespValue::Set(items) | RespValue::Push(items) => {
                let arr = v8::Array::new(scope, items.len() as i32);
                for (idx, item) in items.into_iter().enumerate() {
                    // Nested errors become error envelopes; siblings survive.
                    let v = resp_to_v8(scope, item, true)?;
                    arr.create_data_property(scope, idx_key(scope, idx as u32), v);
                }
                Some(arr.into())
            }
            RespValue::Map(entries) => {
                let needs_map = entries.iter().any(|(k, _)| match k {
                    RespValue::SimpleString(_) | RespValue::Integer(_) => false,
                    RespValue::BulkString(b) => std::str::from_utf8(b).is_err(),
                    _ => true,
                });
                if needs_map {
                    // Binary/non-string keys cannot be JS object keys without
                    // lossy conversion: return a real Map with byte-exact keys.
                    let map = js_map_new(scope)?;
                    for (k, v) in entries {
                        let key_v8 = resp_to_v8(scope, k, true)?;
                        let val_v8 = resp_to_v8(scope, v, true)?;
                        if !js_map_set(scope, map, key_v8, val_v8) {
                            return None;
                        }
                    }
                    Some(map.into())
                } else {
                    let obj = response(scope);
                    for (k, v) in entries {
                        let key_str = match k {
                            RespValue::SimpleString(s) => s,
                            RespValue::BulkString(b) => match std::str::from_utf8(&b) {
                                Ok(t) => t.to_owned(),
                                Err(_) => continue,
                            },
                            RespValue::Integer(i) => i.to_string(),
                            _ => continue,
                        };
                        let val_v8 = resp_to_v8(scope, v, true)?;
                        set(scope, obj, &key_str, val_v8);
                    }
                    Some(obj.into())
                }
            }
        }
    }

    fn resp_hgetall_to_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: RespValue,
    ) -> Option<v8::Local<'s, v8::Value>> {
        let pairs: Vec<(RespValue, RespValue)> = match val {
            RespValue::Map(entries) => entries,
            RespValue::Array(items) => {
                let mut pairs = Vec::with_capacity(items.len() / 2);
                let mut iter = items.into_iter();
                while let Some(k) = iter.next() {
                    let Some(v) = iter.next() else { break };
                    pairs.push((k, v));
                }
                pairs
            }
            RespValue::Null => return Some(response(scope).into()),
            _ => return None,
        };
        let needs_map = pairs.iter().any(|(k, _)| match k {
            RespValue::SimpleString(_) => false,
            RespValue::BulkString(b) => std::str::from_utf8(b).is_err(),
            _ => true,
        });
        if needs_map {
            let map = js_map_new(scope)?;
            for (k, v) in pairs {
                let key_v8 = resp_to_v8(scope, k, true)?;
                let val_v8 = resp_to_v8(scope, v, true)?;
                if !js_map_set(scope, map, key_v8, val_v8) {
                    return None;
                }
            }
            Some(map.into())
        } else {
            let obj = response(scope);
            for (k, v) in pairs {
                let key = match k {
                    RespValue::BulkString(b) => match std::str::from_utf8(&b) {
                        Ok(t) => t.to_owned(),
                        Err(_) => continue,
                    },
                    RespValue::SimpleString(s) => s,
                    _ => continue,
                };
                let val_v8 = resp_to_v8(scope, v, true)?;
                set(scope, obj, &key, val_v8);
            }
            Some(obj.into())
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
                    let mut errs: Vec<(usize, MessagingError)> = Vec::new();
                    for (idx, val) in vals.into_iter().enumerate() {
                        let top_err = match &val {
                            RespValue::SimpleError(m) => Some(sanitize_redis_error(m)),
                            RespValue::BulkError(b) => {
                                Some(sanitize_redis_error(&String::from_utf8_lossy(b)))
                            }
                            _ => None,
                        };
                        if let Some(err) = top_err {
                            // Out-of-band error slot: a server-supplied map
                            // can no longer forge the error marker.
                            arr.create_data_property(
                                scope,
                                idx_key(scope, idx as u32),
                                v8::null(scope).into(),
                            );
                            errs.push((idx, err));
                        } else if let Some(js_val) = resp_to_v8(scope, val, true) {
                            arr.create_data_property(scope, idx_key(scope, idx as u32), js_val);
                        }
                    }
                    let err_arr = v8::Array::new(scope, errs.len() as i32);
                    for (i, (idx, err)) in errs.into_iter().enumerate() {
                        let eo = response(scope);
                        set(
                            scope,
                            eo,
                            "index",
                            v8::Number::new(scope, idx as f64).into(),
                        );
                        let code_str = format!("VAEL_REDIS_{}", err.kind().as_suffix());
                        if let Some(c) = v8::String::new(scope, &code_str) {
                            set(scope, eo, "code", c.into());
                        }
                        if let Some(m) = v8::String::new(scope, &err.to_string()) {
                            set(scope, eo, "message", m.into());
                        }
                        err_arr.create_data_property(scope, idx_key(scope, i as u32), eo.into());
                    }
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", arr.into());
                    set(scope, object, "errors", err_arr.into());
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
        let (key, secs, flags) = match input.0 {
            Ok(v) => v,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let client = match get_redis_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let mut args = vec![b"EXPIRE".to_vec(), key, secs.to_string().into_bytes()];
        args.extend(flags);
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
        match sub.next().await {
            Ok(opt) => RedisOpOutcome::SubMessage(opt),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_sub_unsubscribe(
        state: Rc<RefCell<OpState>>,
        #[smi] sub_rid: ResourceId,
        #[scoped] channels: RedisArgsInput,
    ) -> RedisOpOutcome {
        let ch = match channels.0 {
            Ok(c) => c,
            Err(e) => return RedisOpOutcome::Err(e),
        };
        let sub = match state
            .borrow()
            .resource_table
            .get::<RedisSubResource>(sub_rid)
        {
            Ok(r) => r.sub.clone(),
            Err(_) => return RedisOpOutcome::Unit,
        };
        match sub.unsubscribe(ch).await {
            Ok(()) => RedisOpOutcome::Unit,
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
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
    async fn op_vael_redis_transaction(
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
        match client.transaction(&cmds).await {
            Ok(val) => RedisOpOutcome::Value(val),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_blocking_command(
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
        match client.blocking_command(&args).await {
            Ok(val) => RedisOpOutcome::Value(val),
            Err(e) => RedisOpOutcome::Err(BindingFailure::from_core("VAEL_REDIS", e)),
        }
    }

    #[op2]
    async fn op_vael_redis_psubscribe(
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
        match client.psubscribe(channels).await {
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
            let _ = res.client.close().await;
        }
        RedisOpOutcome::Unit
    }

    /// One-shot handoff of the private Redis error-envelope symbol:
    /// returns it to the bootstrap `vaelEnv` capture only once, then
    /// `undefined` forever. Never touches `globalThis`.
    #[op2]
    fn op_vael_redis_take_error_symbol<'s, 'i>(
        scope: &mut v8::PinScope<'s, 'i>,
    ) -> v8::Local<'s, v8::Value> {
        match super::redis_error_symbol_take_once(scope) {
            Some(sym) => sym.into(),
            None => v8::undefined(scope).into(),
        }
    }

    #[op2(fast)]
    fn op_vael_redis_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
        value.is_proxy()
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
            op_vael_redis_transaction,
            op_vael_redis_blocking_command,
            op_vael_redis_psubscribe,
            op_vael_redis_take_error_symbol,
            op_vael_redis_is_proxy,
        ],
        docs = "Opt-in async Redis RESP2/RESP3 host ops for `vael:redis`."
    );
}

#[cfg(feature = "vael-redis")]
pub(crate) use redis_ops::vaeljs_redis;

#[cfg(feature = "vael-redis")]
pub(crate) const REDIS_IMPL_SOURCE: &str = r#"const redis = (() => {
    // Every intrinsic below is the BOOTSTRAP-captured value destructured
    // by the lazy factory wrapper from the frozen vaelEnv bag (captured
    // in vael.js before user code ran) — never a live prototype read at
    // import time, so user mutation of Promise/Map/Set/Array/Object
    // prototypes before a dynamic import cannot be captured here.
    // `ops`, `freeze`, and `defineProperty` likewise come from vaelEnv.
    const isArray = arrayIsArray;
    const reflectApply = bootstrapReflectApply;
    // `promiseCtor` and `setCtor` are the bootstrap-captured values
    // destructured from the frozen vaelEnv bag by the lazy factory
    // wrapper (never live globals at import time).
    const objectDefineProperty = defineProperty;
    const objectGetOwnPropertyDescriptor = getOwnPropertyDescriptorFn;
    const setAdd = setAddFn;
    const setDelete = setDeleteFn;
    const setClear = setClearFn;
    const setForEach = setForEachFn;
    const setHas = setHasFn;
    const mapForEach = mapForEachFn;
    const mapSet = mapSetFn;
    const arrayPush = arrayPushFn;
    const errorCtor = Error;
    const typeErrorCtor = TypeError;
    const rangeErrorCtor = RangeError;
    const objectKeys = objectKeysFn;
    const objectEntries = objectEntriesFn;
    const hasOwn = objectHasOwnFn;
    const strToUpper = stringToUpperCaseFn;
    const uint8ArrayCtor = Uint8Array;
    const mapCtor = Map;
    const stringCtor = String;
    // Private unforgeable error-envelope marker: the per-isolate Symbol
    // created by the Rust host and handed DIRECTLY through the frozen
    // bootstrap vaelEnv bag (one-shot op, before user code). globalThis
    // is never read or written. Never Symbol.for.
    const redisErrorSymbol = bootstrapRedisErrorSymbol ?? Symbol();
    const getOwnPropertyDescriptor = getOwnPropertyDescriptorFn;
    // abortSignalAbortedGet / eventTargetAddEventListener /
    // eventTargetRemoveEventListener are the bootstrap-captured values
    // destructured by the lazy factory wrapper (before user code).
    const MAX_COMMAND_ARGS = 1048576;
    // `objectCreate` is the bootstrap-captured value destructured
    // from the frozen vaelEnv bag by the lazy factory wrapper.
    const asyncDispose = typeof primordials.symbolAsyncDispose === "symbol" ? primordials.symbolAsyncDispose : null;
    // Built EMPTY and populated exclusively through the
    // bootstrap-captured `setAddFn` via Reflect.apply: mutating
    // `Set.prototype.add` or `Array.prototype[Symbol.iterator]`
    // before dynamic import can neither corrupt the set nor defeat
    // the stateful-command guard (a `new Set([...])` literal would
    // consult the live prototype/iterator at import time).
    const STATEFUL_CMDS = new setCtor();
    const statefulCmdNames = [
        "MULTI", "EXEC", "DISCARD", "WATCH", "UNWATCH", "SELECT", "QUIT",
        "SUBSCRIBE", "PSUBSCRIBE", "SSUBSCRIBE", "UNSUBSCRIBE",
        "PUNSUBSCRIBE", "SUNSUBSCRIBE", "MONITOR", "AUTH", "HELLO",
        "CLIENT", "RESET", "READONLY", "READWRITE", "ASKING",
    ];
    for (let sci = 0; sci < statefulCmdNames.length; sci++) {
        reflectApply(setAdd, STATEFUL_CMDS, [statefulCmdNames[sci]]);
    }
    class RedisError extends errorCtor {
        constructor(code, message) {
            super(message);
            defineProperty(this, "name", { __proto__: null, value: "RedisError", writable: true, enumerable: false, configurable: true });
            defineProperty(this, "code", { __proto__: null, value: code, writable: true, enumerable: true, configurable: true });
        }
    }
    function errorFromResponse(res) {
        if (res && res.name === "TypeError") return new typeErrorCtor(res.message);
        if (res && res.name === "RangeError") return new rangeErrorCtor(res.message);
        return new RedisError(res ? res.code : "VAEL_REDIS_IO", res ? res.message : "Redis operation failed");
    }
    function isErrorEnvelope(v) {
        if (!v || typeof v !== "object" || isArray(v) || v instanceof uint8ArrayCtor) return false;
        // Own-property presence only (never walk the prototype chain):
        // the private symbol cannot be forged by JS or broker data.
        if (!reflectApply(hasOwn, v, [redisErrorSymbol]) || v[redisErrorSymbol] !== true) return false;
        const ks = objectKeys(v);
        if (ks.length !== 2) return false;
        return reflectApply(hasOwn, v, ["code"]) && reflectApply(hasOwn, v, ["message"])
            && typeof v.code === "string" && typeof v.message === "string";
    }
    // Reads array elements via own data descriptors only: holes, getters,
    // and Proxy traps are rejected instead of being evaluated in JS.
    function ownArrayValues(arr) {
        // Reject Proxies and over-cap arrays BEFORE any descriptor reads.
        if (typeof ops.op_vael_redis_is_proxy === "function" && ops.op_vael_redis_is_proxy(arr)) {
            throw new typeErrorCtor("command arguments must be own data values");
        }
        if (arr.length > MAX_COMMAND_ARGS) throw new rangeErrorCtor("command argument count exceeds limit");
        const out = [];
        for (let i = 0; i < arr.length; i++) {
            const d = getOwnPropertyDescriptor(arr, stringCtor(i));
            if (!d || !reflectApply(hasOwn, d, ["value"])) throw new typeErrorCtor("command arguments must be own data values");
            // defineProperty (not push): a polluted Array.prototype
            // index setter must never swallow element 0.
            defineProperty(out, stringCtor(i), { __proto__: null, value: d.value, enumerable: true, writable: true, configurable: true });
        }
        return out;
    }
    function convertValue(v) {
        if (isArray(v)) {
            const out = new Array(v.length);
            for (let i = 0; i < v.length; i++) defineProperty(out, stringCtor(i), { __proto__: null, value: convertValue(v[i]), enumerable: true, writable: true, configurable: true });
            return out;
        }
        if (isErrorEnvelope(v)) return new RedisError(v.code, v.message);
        if (v && typeof v === "object" && !(v instanceof uint8ArrayCtor)) {
            if (v instanceof mapCtor) {
                // Recursively convert keys AND values so nested RESP3
                // error envelopes inside maps become RedisError too.
                const out = new mapCtor();
                reflectApply(mapForEach, v, [(val, key) => {
                    reflectApply(mapSet, out, [convertValue(key), convertValue(val)]);
                }]);
                return out;
            }
            { const ks = objectKeys(v); for (let i = 0; i < ks.length; i++) { const k = ks[i]; v[k] = convertValue(v[k]); } }
            return v;
        }
        return v;
    }
    function unwrap(res) {
        if (res && res.ok) return convertValue(res.value);
        throw errorFromResponse(res);
    }
    function attachDispose(obj, fn) {
        if (asyncDispose !== null) {
            defineProperty(obj, asyncDispose, { __proto__: null, value: fn, enumerable: false, writable: false, configurable: false });
        }
        return freeze(obj);
    }
    // Null-prototype copy of a handle literal: an object with no
    // prototype has NO `then` property, so when it is returned from
    // an `async function` the promise-resolution machinery can never
    // read a (possibly poisoned) `Object.prototype.then` getter and
    // reject after the native handle was already acquired.
    function nullProtoHandle(obj) {
        const out = objectCreate(null);
        const ks = objectKeys(obj);
        for (let i = 0; i < ks.length; i++) {
            objectDefineProperty(out, ks[i], { __proto__: null, value: obj[ks[i]], enumerable: true, writable: true, configurable: true });
        }
        return out;
    }
    // Species-free indexed settlement: all promises in `arr` are
    // already started before this is called, and `await` uses the
    // internal `%PromiseResolve%` + `PerformPromiseThen(..,
    // undefined)` path without consulting `constructor` or
    // `Symbol.species` — never `Promise.allSettled` (live iterator).
    async function settleAllIndexed(arr) {
        for (let i = 0; i < arr.length; i++) {
            try { await arr[i]; } catch {}
        }
    }
    // Brand-checked aborted read via the BOOTSTRAP-captured getter
    // (throws on non-signal receivers). Fails closed with TypeError if
    // the capture is missing — never falls back to a live property read.
    function readAborted(sig) {
        if (typeof abortSignalAbortedGet !== "function") {
            throw new typeErrorCtor("signal must be an AbortSignal");
        }
        return reflectApply(abortSignalAbortedGet, sig, []) === true;
    }
    function validateSignal(signal) {
        if (signal === undefined || signal === null) return null;
        if (typeof signal !== "object") {
            throw new typeErrorCtor("signal must be an AbortSignal");
        }
        // Single brand validation per call: instanceof the
        // bootstrap-captured AbortSignal constructor AND the captured
        // getter must accept the receiver (native getters throw for
        // non-signals); captured EventTarget methods must exist. No
        // live listener lookups on the signal itself.
        if (typeof abortSignalCtor !== "function" || !(signal instanceof abortSignalCtor)) {
            throw new typeErrorCtor("signal must be an AbortSignal");
        }
        try {
            readAborted(signal);
        } catch {
            throw new typeErrorCtor("signal must be an AbortSignal");
        }
        if (typeof eventTargetAddEventListener !== "function"
            || typeof eventTargetRemoveEventListener !== "function") {
            throw new typeErrorCtor("signal must be an AbortSignal");
        }
        return signal;
    }
    // Reads an own DATA property (rejecting accessors) without walking the
    // prototype chain or invoking getters on the options object itself.
    function ownDataValue(obj, key) {
        if (typeof ops.op_vael_redis_is_proxy === "function" && ops.op_vael_redis_is_proxy(obj)) {
            throw new typeErrorCtor("options properties must be data properties");
        }
        const d = getOwnPropertyDescriptor(obj, key);
        if (!d) return undefined;
        if (!reflectApply(hasOwn, d, ["value"])) throw new typeErrorCtor("options properties must be data properties");
        return d.value;
    }
    // `sig` must already be validated (validateSignal) BEFORE the wrapped
    // operation is launched. Listener registration/removal failures are
    // contained: the returned promise always settles, and the wrapped
    // promise always has a catch handler attached.
    function withSignal(promise, sig) {
        if (sig === null) return promise;
        // Species-free swallow via async/await (R8): `await` never
        // consults `constructor`/`Symbol.species` or a live `then`.
        (async () => { try { await promise; } catch {} })();
        let isAborted = false;
        try {
            isAborted = readAborted(sig);
        } catch {
            throw new typeErrorCtor("signal must be an AbortSignal");
        }
        if (isAborted) throw new RedisError("VAEL_REDIS_CLOSED", "operation aborted");
        return new promiseCtor((resolve, reject) => {
            const onAbort = () => reject(new RedisError("VAEL_REDIS_CLOSED", "operation aborted"));
            try {
                // Bootstrap-captured EventTarget methods via Reflect.apply.
                reflectApply(eventTargetAddEventListener, sig, ["abort", onAbort, { once: true }]);
            } catch (e) {
                reject(e);
                return;
            }
            const cleanup = () => {
                try { reflectApply(eventTargetRemoveEventListener, sig, ["abort", onAbort]); } catch {}
            };
            // Species-free settlement via async/await (R8).
            (async () => {
                try {
                    const v = await promise;
                    cleanup();
                    resolve(v);
                } catch (e) {
                    cleanup();
                    reject(e);
                }
            })();
        });
    }
    function checkStateful(cmd) {
        if (typeof cmd !== "string" || cmd.length === 0) throw new typeErrorCtor("Redis command must be a non-empty string");
        const upper = reflectApply(strToUpper, cmd, []);
        if (reflectApply(setHas, STATEFUL_CMDS, [upper])) {
            if (upper === "AUTH" || upper === "HELLO") {
                throw new typeErrorCtor("use connect({ username, password }) for credentials; command() rejects AUTH/HELLO");
            }
            throw new typeErrorCtor("stateful command requires a pinned connection; use transaction() or pipeline()");
        }
        return upper;
    }
    async function connect(options) {
        // Signal is read as own data and brand-validated ONCE, before the
        // connect op is launched.
        let sig = null;
        if (options && typeof options === "object") {
            sig = validateSignal(ownDataValue(options, "signal"));
            if (sig && readAborted(sig)) throw new RedisError("VAEL_REDIS_CLOSED", "operation aborted");
        }
        const connectPromise = (async () => {
            const res = await ops.op_vael_redis_connect(options);
            if (!res || !res.ok) unwrap(res);
            return res.id;
        })();
        let rid;
        if (sig) {
            try {
                rid = await withSignal(connectPromise, sig);
            } catch (e) {
                // Abort or listener failure: the connect op may still
                // complete in the background — close its rid when it does
                // so no live client is stranded, and swallow the chain.
                // Species-free via async/await (R8): close in the
                // background when the connect op eventually lands.
                (async () => {
                    try {
                        const id = await connectPromise;
                        try { await ops.op_vael_redis_close(id); } catch {}
                    } catch {}
                })();
                throw e;
            }
        } else {
            rid = await connectPromise;
        }
        if (sig && readAborted(sig)) {
            try { await ops.op_vael_redis_close(rid); } catch {}
            throw new RedisError("VAEL_REDIS_CLOSED", "operation aborted");
        }
        // Post-open setup is wrapped: ANY throw during JS facade
        // construction (poisoned prototypes, Symbol.species, freeze,
        // ...) releases the newly opened native handle instead of
        // stranding a live client.
        try {
        let closed = false;
        const activeSubs = new setCtor();
        function ensureOpen() {
            if (closed) throw new RedisError("VAEL_REDIS_CLOSED", "Redis client is closed");
        }
        function assertTotalArgsWithinLimit(total) {
            if (total > MAX_COMMAND_ARGS) throw new rangeErrorCtor("command argument count exceeds limit");
        }
        function isProxyValue(v) {
            return typeof ops.op_vael_redis_is_proxy === "function" && ops.op_vael_redis_is_proxy(v);
        }
        // Object-form argument builder for hset/mset:
        // 1. Proxy rejected FIRST (before instanceof/entries/reads);
        // 2. plain non-null non-array non-TypedArray object only;
        // 3. own keys via captured `reflectOwnKeys` — symbol keys,
        //    non-enumerable keys, and accessor descriptors rejected
        //    via captured `objectGetOwnPropertyDescriptor`, and the
        //    TOTAL arg count (`keys*2 + prefix`) checked against
        //    MAX_COMMAND_ARGS BEFORE any value is copied;
        // 4. outgoing array built via `objectDefineProperty`
        //    own-index writes (never inherited index setters).
        function plainObjectFlatArgs(obj, cmdName, key, prefixLen, emptyMsg) {
            if (isProxyValue(obj)) throw new typeErrorCtor(emptyMsg);
            if (!obj || typeof obj !== "object" || isArray(obj)) {
                throw new typeErrorCtor(emptyMsg);
            }
            // Prototype-safe plain-object check: reading the
            // receiver's [[Prototype]] slot via the bootstrap-captured
            // `Object.getPrototypeOf` never walks the chain and never
            // invokes a trap on the prototype (even a Proxy
            // prototype), unlike `instanceof`. A plain object has
            // `Object.prototype` or `null` here; `Uint8Array`, `Array`,
            // `Map`, `Date`, and custom classes are all rejected.
            const proto = objectGetPrototypeOf(obj);
            if (proto !== objectProto && proto !== null) throw new typeErrorCtor(emptyMsg);
            const keys = reflectApply(reflectOwnKeys, undefined, [obj]);
            // Pre-loop total-count check BEFORE reading any property
            // descriptor or copying any value.
            assertTotalArgsWithinLimit(keys.length * 2 + prefixLen);
            const stringKeys = [];
            let skIdx = 0;
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                if (typeof k !== "string") throw new typeErrorCtor("object keys must be strings");
                const d = objectGetOwnPropertyDescriptor(obj, k);
                if (!d || d.enumerable !== true || !reflectApply(hasOwn, d, ["value"])) {
                    throw new typeErrorCtor("object properties must be enumerable data properties");
                }
                objectDefineProperty(stringKeys, stringCtor(skIdx++), { __proto__: null, value: k, enumerable: true, writable: true, configurable: true });
            }
            if (stringKeys.length === 0) throw new typeErrorCtor(emptyMsg);
            const flat = [];
            let idx = 0;
            const put = (v) => {
                objectDefineProperty(flat, stringCtor(idx++), { __proto__: null, value: v, enumerable: true, writable: true, configurable: true });
            };
            put(cmdName);
            if (prefixLen === 2) put(key);
            for (let i = 0; i < stringKeys.length; i++) {
                const k = stringKeys[i];
                const d = objectGetOwnPropertyDescriptor(obj, k);
                put(k);
                put(d.value);
            }
            return flat;
        }
        async function command(cmd, ...args) {
            ensureOpen();
            let signalArg;
            let opArgs;
            // Proxy-before-read: reject a Proxy command (or args array)
            // BEFORE touching `.length` or any property on it, so its
            // traps never run.
            if (isProxyValue(cmd) || (args.length > 0 && isProxyValue(args[0]) && isArray(args[0]))) {
                throw new typeErrorCtor("command arguments must be own data values");
            }
            if (isArray(cmd)) {
                // command(argsArray[, opts]) form. The first element is
                // read through own-data descriptors (ownArrayValues), never
                // a live index read that could invoke a getter.
                if (cmd.length === 0) throw new typeErrorCtor("Redis command must be a non-empty string");
                assertTotalArgsWithinLimit(cmd.length);
                opArgs = ownArrayValues(cmd);
                checkStateful(opArgs[0]);
                if (args.length > 1) throw new typeErrorCtor("invalid command options");
                if (args.length === 1) {
                    const o = args[0];
                    if (!o || typeof o !== "object") throw new typeErrorCtor("invalid command options");
                    signalArg = ownDataValue(o, "signal");
                }
            } else {
                checkStateful(cmd);
                if (args.length > 0 && isArray(args[0])) {
                    // Count the prepended command name BEFORE copying:
                    // args.length === MAX_COMMAND_ARGS here means a
                    // total of MAX_COMMAND_ARGS + 1.
                    assertTotalArgsWithinLimit(args[0].length + 1);
                    const vals = ownArrayValues(args[0]);
                    opArgs = [cmd];
                    for (let i = 0; i < vals.length; i++) reflectApply(arrayPush, opArgs, [vals[i]]);
                    if (args.length > 1) {
                        const o = args[1];
                        if (args.length > 2 || !o || typeof o !== "object") throw new typeErrorCtor("invalid command options");
                        signalArg = ownDataValue(o, "signal");
                    }
                } else {
                    assertTotalArgsWithinLimit(args.length + 1);
                    opArgs = [cmd];
                    for (let i = 0; i < args.length; i++) reflectApply(arrayPush, opArgs, [args[i]]);
                }
            }
            // Validate + pre-check the signal BEFORE launching any host op:
            // an already-aborted signal rejects without touching the wire.
            const sig = validateSignal(signalArg);
            if (sig && readAborted(sig)) throw new RedisError("VAEL_REDIS_CLOSED", "operation aborted");
            const p = (async () => unwrap(await ops.op_vael_redis_command(rid, opArgs)))();
            return await withSignal(p, sig);
        }
        async function blockingCommand(cmd, ...args) {
            ensureOpen();
            checkStateful(cmd);
            assertTotalArgsWithinLimit(args.length + 1);
            const barr = [cmd];
            for (let i = 0; i < args.length; i++) reflectApply(arrayPush, barr, [args[i]]);
            return unwrap(await ops.op_vael_redis_blocking_command(rid, barr));
        }
        // Variadic helper plumbing: enforce totalArgs (including the
        // command name and any key) > MAX_COMMAND_ARGS BEFORE copying
        // any element into the outbound array (no spread/iterator use).
        function unkeyedCommandArgs(name, rest) {
            assertTotalArgsWithinLimit(rest.length + 1);
            const arr = [name];
            for (let i = 0; i < rest.length; i++) reflectApply(arrayPush, arr, [rest[i]]);
            return arr;
        }
        function keyedCommandArgs(name, key, rest) {
            assertTotalArgsWithinLimit(rest.length + 2);
            const arr = [name, key];
            for (let i = 0; i < rest.length; i++) reflectApply(arrayPush, arr, [rest[i]]);
            return arr;
        }
        async function ping(message) {
            ensureOpen();
            return message === undefined ? await command("PING") : await command("PING", message);
        }
        async function get(key) { return await command("GET", key); }
        async function set(key, value, opts) {
            ensureOpen();
            return unwrap(await ops.op_vael_redis_set_with_opts(rid, ["SET", key, value], opts));
        }
        async function del(...keys) {
            if (keys.length === 0) throw new typeErrorCtor("del requires at least one key");
            return await command(unkeyedCommandArgs("DEL", keys));
        }
        async function exists(...keys) {
            if (keys.length === 0) throw new typeErrorCtor("exists requires at least one key");
            return await command(unkeyedCommandArgs("EXISTS", keys));
        }
        async function expire(key, seconds, opts) {
            ensureOpen();
            let flags = [];
            if (opts !== undefined) {
                if (!opts || typeof opts !== "object" || isArray(opts)) throw new typeErrorCtor("expire options must be a plain object");
                let nx = false, xx = false, gt = false, lt = false;
                const optKeyList = objectKeys(opts);
                for (let oi = 0; oi < optKeyList.length; oi++) {
                    const k = optKeyList[oi];
                    const v = opts[k];
                    if (k === "nx") { if (typeof v !== "boolean") throw new typeErrorCtor("expire nx must be a boolean"); nx = v; }
                    else if (k === "xx") { if (typeof v !== "boolean") throw new typeErrorCtor("expire xx must be a boolean"); xx = v; }
                    else if (k === "gt") { if (typeof v !== "boolean") throw new typeErrorCtor("expire gt must be a boolean"); gt = v; }
                    else if (k === "lt") { if (typeof v !== "boolean") throw new typeErrorCtor("expire lt must be a boolean"); lt = v; }
                    else throw new typeErrorCtor("unknown expire option");
                }
                if (nx && xx) throw new typeErrorCtor("expire nx and xx are mutually exclusive");
                if (gt && lt) throw new typeErrorCtor("expire gt and lt are mutually exclusive");
                if (nx) reflectApply(arrayPush, flags, ["NX"]);
                if (xx) reflectApply(arrayPush, flags, ["XX"]);
                if (gt) reflectApply(arrayPush, flags, ["GT"]);
                if (lt) reflectApply(arrayPush, flags, ["LT"]);
            }
            return unwrap(await ops.op_vael_redis_expire(rid, [key, seconds, flags]));
        }
        async function incr(key) { return await command("INCR", key); }
        async function incrby(key, delta) { return await command("INCRBY", key, delta); }
        async function decr(key) { return await command("DECR", key); }
        async function decrby(key, delta) { return await command("DECRBY", key, delta); }
        async function ttl(key) { return await command("TTL", key); }
        async function persist(key) { return await command("PERSIST", key); }
        async function expireat(key, unixSeconds) { return await command("EXPIREAT", key, unixSeconds); }
        async function hget(key, field) { return await command("HGET", key, field); }
        async function hset(key, field, value) {
            if (value === undefined && field && typeof field === "object") {
                // Proxy first: reject BEFORE any instanceof,
                // Object.entries, or property access on `field`.
                if (isProxyValue(field)) throw new typeErrorCtor("hset requires a plain object of field/value pairs");
                // Object-form only for plain objects (proto is
                // `Object.prototype` or `null`, read without walking
                // the chain / firing a Proxy-prototype trap). Binary
                // `Uint8Array` field names and other non-plain objects
                // fall through to the three-argument form below.
                if (!isArray(field)) {
                    const fieldProto = objectGetPrototypeOf(field);
                    if (fieldProto === objectProto || fieldProto === null) {
                        return await command(plainObjectFlatArgs(field, "HSET", key, 2, "hset requires at least one field"));
                    }
                }
            }
            return await command("HSET", key, field, value);
        }
        async function hdel(key, ...fields) {
            if (fields.length === 0) throw new typeErrorCtor("hdel requires at least one field");
            return await command(keyedCommandArgs("HDEL", key, fields));
        }
        async function hmget(key, ...fields) { return await command(keyedCommandArgs("HMGET", key, fields)); }
        async function hincrby(key, field, delta) { return await command("HINCRBY", key, field, delta); }
        async function hgetall(key) {
            ensureOpen();
            return unwrap(await ops.op_vael_redis_hgetall(rid, ["HGETALL", key]));
        }
        async function mget(...keys) {
            if (keys.length === 0) throw new typeErrorCtor("mget requires at least one key");
            return await command(unkeyedCommandArgs("MGET", keys));
        }
        async function mset(values) {
            // Proxy first (inside plainObjectFlatArgs, before any
            // instanceof/entries/read), then plain-object validation,
            // descriptor checks, and the pre-copy arg-count limit.
            return await command(plainObjectFlatArgs(values, "MSET", undefined, 1, "mset requires an object of key/value pairs"));
        }
        async function sadd(key, ...members) {
            if (members.length === 0) throw new typeErrorCtor("sadd requires at least one member");
            return await command(keyedCommandArgs("SADD", key, members));
        }
        async function smembers(key) { return await command("SMEMBERS", key); }
        async function srem(key, ...members) {
            if (members.length === 0) throw new typeErrorCtor("srem requires at least one member");
            return await command(keyedCommandArgs("SREM", key, members));
        }
        async function lpush(key, ...vals) {
            if (vals.length === 0) throw new typeErrorCtor("lpush requires at least one value");
            return await command(keyedCommandArgs("LPUSH", key, vals));
        }
        async function rpush(key, ...vals) {
            if (vals.length === 0) throw new typeErrorCtor("rpush requires at least one value");
            return await command(keyedCommandArgs("RPUSH", key, vals));
        }
        async function lpop(key) { return await command("LPOP", key); }
        async function rpop(key) { return await command("RPOP", key); }
        async function lrange(key, start, stop) {
            ensureOpen();
            return unwrap(await ops.op_vael_redis_lrange(rid, [key, start, stop]));
        }
        async function publish(channel, message) { return await command("PUBLISH", channel, message); }
        async function subscribeImpl(channels, onMessage, pattern) {
            ensureOpen();
            if (typeof onMessage !== "function") throw new typeErrorCtor("onMessage must be a function");
            const subRes = pattern
                ? await ops.op_vael_redis_psubscribe(rid, channels)
                : await ops.op_vael_redis_subscribe(rid, channels);
            if (!subRes || !subRes.ok) unwrap(subRes);
            const subRid = subRes.id;
            // Client closed while the native subscribe was in flight:
            // close the fresh subscription instead of stranding it.
            if (closed) {
                try { await ops.op_vael_redis_sub_close(subRid); } catch {}
                throw new RedisError("VAEL_REDIS_CLOSED", "Redis client is closed");
            }
            // Post-open setup wrapped: any throw during facade
            // construction closes the fresh native subscription
            // (and unregisters it) instead of stranding it.
            let activeEntry = null;
            try {
            let subClosed = false;
            let closingPromise = null;
            let lastError = null;
            let settleResolve;
            let settleReject;
            const closedPromise = new promiseCtor((resolve, reject) => {
                settleResolve = resolve;
                settleReject = reject;
            });
            // Species-free swallow via async/await (R8).
            (async () => { try { await closedPromise; } catch {} })();
            let handlerDepth = 0;
            const pump = (async () => {
                let pumpError = null;
                let hasPumpError = false;
                try {
                    while (!subClosed) {
                        const ev = await ops.op_vael_redis_sub_next(subRid);
                        if (!ev || !ev.ok) {
                            pumpError = errorFromResponse(ev);
                            hasPumpError = true;
                            break;
                        }
                        if (ev.done) break;
                        handlerDepth++;
                        try {
                            await onMessage(ev.message, ev.channel);
                        } catch (e) {
                            pumpError = e;
                            hasPumpError = true;
                            break;
                        } finally {
                            handlerDepth--;
                        }
                    }
                } catch (e) {
                    pumpError = e;
                    hasPumpError = true;
                } finally {
                    subClosed = true;
                    reflectApply(setDelete, activeSubs, [closeSub]);
                    try { await ops.op_vael_redis_sub_close(subRid); } catch {}
                    if (hasPumpError) {
                        lastError = pumpError;
                        settleReject(pumpError);
                    } else {
                        settleResolve();
                    }
                }
            })();
            async function closeSub() {
                if (closingPromise) return await closingPromise;
                subClosed = true;
                reflectApply(setDelete, activeSubs, [closeSub]);
                closingPromise = (async () => {
                    try {
                        await ops.op_vael_redis_sub_close(subRid);
                    } finally {
                        // Callback-initiated close runs inside the pump's
                        // handler: awaiting the pump here would deadlock.
                        if (handlerDepth === 0) await pump;
                    }
                })();
                return await closingPromise;
            }
            async function unsubscribe(...unsubChannels) {
                if (subClosed) return;
                if (unsubChannels.length === 0) {
                    await closeSub();
                    return;
                }
                unwrap(await ops.op_vael_redis_sub_unsubscribe(subRid, unsubChannels));
            }
            activeEntry = closeSub;
            reflectApply(setAdd, activeSubs, [closeSub]);
            const subObj = nullProtoHandle({ unsubscribe, close: closeSub, closed: closedPromise });
            defineProperty(subObj, "lastError", { __proto__: null, get() { return lastError; }, enumerable: true, configurable: false });
            return attachDispose(subObj, closeSub);
            } catch (setupErr) {
                if (activeEntry !== null) {
                    try { reflectApply(setDelete, activeSubs, [activeEntry]); } catch {}
                }
                try { await ops.op_vael_redis_sub_close(subRid); } catch {}
                throw setupErr;
            }
        }
        // Plain non-async forwarders (R9): returning subscribeImpl's
        // promise directly avoids async-promise adoption (`.then` /
        // `Symbol.species` lookup on the intermediate promise).
        // subscribeImpl is async, so its sync validation failures
        // still surface as rejections, exactly as before.
        function subscribe(channels, onMessage) {
            return subscribeImpl(channels, onMessage, false);
        }
        function psubscribe(patterns, onMessage) {
            return subscribeImpl(patterns, onMessage, true);
        }
        async function pipeline(commands, opts) {
            ensureOpen();
            if (isProxyValue(commands)) throw new typeErrorCtor("pipeline commands must be an array");
            if (!isArray(commands)) throw new typeErrorCtor("pipeline commands must be an array");
            let signalArg;
            if (opts !== undefined) {
                if (!opts || typeof opts !== "object") throw new typeErrorCtor("pipeline options must be an object");
                signalArg = ownDataValue(opts, "signal");
            }
            const sig = validateSignal(signalArg);
            if (sig && readAborted(sig)) throw new RedisError("VAEL_REDIS_CLOSED", "operation aborted");
            const p = (async () => {
                const res = await ops.op_vael_redis_pipeline(rid, commands);
                const raw = unwrap(res);
                const infos = res && isArray(res.errors) ? res.errors : [];
                for (let ii = 0; ii < infos.length; ii++) { const info = infos[ii]; defineProperty(raw, stringCtor(info.index), { __proto__: null, value: new RedisError(info.code, info.message), enumerable: true, writable: true, configurable: true }); }
                return raw;
            })();
            return await withSignal(p, sig);
        }
        async function transaction(commands, opts) {
            ensureOpen();
            if (isProxyValue(commands)) throw new typeErrorCtor("transaction commands must be an array");
            if (!isArray(commands)) throw new typeErrorCtor("transaction commands must be an array");
            let signalArg;
            if (opts !== undefined) {
                if (!opts || typeof opts !== "object") throw new typeErrorCtor("transaction options must be an object");
                signalArg = ownDataValue(opts, "signal");
            }
            const sig = validateSignal(signalArg);
            if (sig && readAborted(sig)) throw new RedisError("VAEL_REDIS_CLOSED", "operation aborted");
            const p = (async () => unwrap(await ops.op_vael_redis_transaction(rid, commands)))();
            return await withSignal(p, sig);
        }
        async function close() {
            if (closed) return;
            closed = true;
            try {
                // Snapshot with captured Set primordials only (no live
                // prototype methods, no Array.from on the set), built
                // via objectDefineProperty own-index writes so an
                // inherited Array.prototype numeric setter can never
                // fire during teardown; settled iterator-free.
                const subs = [];
                let subIdx = 0;
                reflectApply(setForEach, activeSubs, [(fn) => { objectDefineProperty(subs, stringCtor(subIdx++), { __proto__: null, value: fn, enumerable: true, writable: true, configurable: true }); }]);
                reflectApply(setClear, activeSubs, []);
                const calls = [];
                let callIdx = 0;
                for (let i = 0; i < subs.length; i++) {
                    let p;
                    try { p = subs[i](); } catch (invokeErr) { p = new promiseCtor((resolve, reject) => reject(invokeErr)); }
                    objectDefineProperty(calls, stringCtor(callIdx++), { __proto__: null, value: p, enumerable: true, writable: true, configurable: true });
                }
                await settleAllIndexed(calls);
            } finally {
                await ops.op_vael_redis_close(rid);
            }
        }
        return attachDispose(nullProtoHandle({
            command, blockingCommand, ping, get, set, del, exists, expire, incr,
            incrby, decr, decrby, ttl, persist, expireat,
            hget, hset, hdel, hmget, hincrby, hgetall, mget, mset,
            sadd, smembers, srem,
            lpush, rpush, lpop, rpop, lrange,
            publish, subscribe, psubscribe, pipeline, transaction, close,
        }), close);
        } catch (setupErr) {
            try { await ops.op_vael_redis_close(rid); } catch {}
            throw setupErr;
        }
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
        let mut alias_pass: Option<Zeroizing<String>> = None;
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
            "username" => {
                cfg.user = optional_string(s, val, 1024, "username must be a string")?;
                Ok(())
            }
            "pass" => {
                if !val.is_undefined() {
                    cfg.pass = Some(copy_v8_secret_string(s, val, 16 * 1024)?);
                }
                Ok(())
            }
            "password" => {
                if !val.is_undefined() {
                    alias_pass = Some(copy_v8_secret_string(s, val, 16 * 1024)?);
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
            "requestTimeoutMs" | "commandTimeoutMs" => {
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
            other => {
                if apply_tls_option(s, &mut cfg.tls_options, other, val)? {
                    Ok(())
                } else {
                    Err(BindingFailure::Type("unknown NATS connect option"))
                }
            }
        })?;
        if !has_host {
            return Err(BindingFailure::Type("NATS connect requires options.host"));
        }
        if cfg.pass.is_none() {
            cfg.pass = alias_pass;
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
        const MAX_NATS_HEADERS: usize = 256;
        let mut out = Vec::new();
        parse_plain_object(scope, value, |s, k, v| {
            if v.is_array() {
                // Capture the length once and read own data properties only;
                // element accessors can neither run nor grow the array past
                // the 256-header cap mid-loop.
                let elems = read_array_own(s, v, MAX_NATS_HEADERS)?;
                if out.len().saturating_add(elems.len()) > MAX_NATS_HEADERS {
                    return Err(BindingFailure::Range(
                        "NATS headers exceed maximum of 256 entries",
                    ));
                }
                for elem in elems {
                    if out.len() >= MAX_NATS_HEADERS {
                        return Err(BindingFailure::Range(
                            "NATS headers exceed maximum of 256 entries",
                        ));
                    }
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

    struct NatsPublishInput(NatsPubReqInput);
    impl<'a> FromV8<'a> for NatsPublishInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_nats_pub_input(scope, value, true, false)))
        }
    }

    struct NatsRequestInput(NatsPubReqInput);
    impl<'a> FromV8<'a> for NatsRequestInput {
        type Error = JsErrorBox;
        fn from_v8<'i>(
            scope: &mut v8::PinScope<'a, 'i>,
            value: v8::Local<'a, v8::Value>,
        ) -> Result<Self, Self::Error> {
            Ok(Self(parse_nats_pub_input(scope, value, false, true)))
        }
    }

    fn parse_nats_pub_input<'s>(
        scope: &v8::PinScope<'s, '_>,
        value: v8::Local<'s, v8::Value>,
        allow_reply: bool,
        allow_timeout: bool,
    ) -> NatsPubReqInput {
        let mut subject = Err(BindingFailure::Type("subject must be a string"));
        let mut payload = Ok(Vec::new());
        let mut reply = Ok(None);
        let mut headers = Ok(None);
        let mut timeout_ms = Ok(None);
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(value) {
            if let Some(s0) = arr.get_index(scope, 0) {
                subject = required_string(scope, s0, 4096, "subject must be a string");
            }
            if let Some(p0) = arr.get_index(scope, 1) {
                payload = read_payload_bytes(scope, p0, MAX_FRAME_BYTES);
            }
            if let Some(opts) = arr.get_index(scope, 2)
                && !opts.is_undefined()
            {
                let mut rep = None;
                let mut hdrs = None;
                let mut tmo = None;
                let res = parse_plain_object(scope, opts, |s, k, v| match k {
                    "reply" => {
                        if !allow_reply {
                            return Err(BindingFailure::Type(
                                "reply is not a valid request option",
                            ));
                        }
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
                        if !allow_timeout {
                            return Err(BindingFailure::Type(
                                "timeoutMs is not a valid publish option",
                            ));
                        }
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
        NatsPubReqInput {
            subject,
            payload,
            reply,
            headers,
            timeout_ms,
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
        LastError(Option<MessagingError>),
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
        let obj = response(scope);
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
            let h_obj = response(scope);
            let mut grouped: std::collections::BTreeMap<String, Vec<String>> =
                std::collections::BTreeMap::new();
            for (k, v) in hdrs {
                grouped.entry(k).or_default().push(v);
            }
            for (k, vals) in grouped {
                let arr = v8::Array::new(scope, vals.len() as i32);
                for (i, v) in vals.into_iter().enumerate() {
                    let vs = v8::String::new(scope, &v)?;
                    arr.create_data_property(scope, idx_key(scope, i as u32), vs.into());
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
                            arr.create_data_property(scope, idx_key(scope, i as u32), js.into());
                        }
                    }
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", arr.into());
                }
                Self::PubAck(ack) => {
                    let obj = response(scope);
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
                Self::LastError(opt) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    match opt {
                        Some(e) => {
                            let eo = response(scope);
                            let code_str = format!("VAEL_NATS_{}", e.kind().as_suffix());
                            if let Some(c) = v8::String::new(scope, &code_str) {
                                set(scope, eo, "code", c.into());
                            }
                            if let Some(m) = v8::String::new(scope, &e.to_string()) {
                                set(scope, eo, "message", m.into());
                            }
                            set(scope, object, "value", eo.into());
                        }
                        None => set(scope, object, "value", v8::null(scope).into()),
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
        #[scoped] input: NatsPublishInput,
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
        #[scoped] input: NatsRequestInput,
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
        match sub.next().await {
            Ok(opt) => NatsOpOutcome::SubNext(opt),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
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
    async fn op_vael_nats_wait_closed(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            // The resource is only ever removed by the close op, so its
            // absence means the connection was cleanly closed.
            Err(_) => return NatsOpOutcome::Unit,
        };
        match client.wait_closed().await {
            Ok(()) => NatsOpOutcome::Unit,
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    fn op_vael_nats_last_error(state: &mut OpState, #[smi] rid: ResourceId) -> NatsOpOutcome {
        let client = match state.resource_table.get::<NatsClientResource>(rid) {
            Ok(r) => r.client.clone(),
            Err(_) => return NatsOpOutcome::LastError(None),
        };
        NatsOpOutcome::LastError(client.last_error())
    }

    #[op2]
    async fn op_vael_nats_js_delete_consumer(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] stream: BoundedString<4096>,
        #[scoped] consumer: BoundedString<4096>,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let stream = match stream.0 {
            Ok(v) => v,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let consumer = match consumer.0 {
            Ok(v) => v,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client.jetstream().delete_consumer(&stream, &consumer).await {
            Ok(v) => NatsOpOutcome::Json(v),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
        }
    }

    #[op2]
    async fn op_vael_nats_js_get_msg(
        state: Rc<RefCell<OpState>>,
        #[smi] rid: ResourceId,
        #[scoped] stream: BoundedString<4096>,
        #[scoped] seq: BoundedString<32>,
    ) -> NatsOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_NATS") {
            return NatsOpOutcome::Err(e);
        }
        let stream = match stream.0 {
            Ok(v) => v,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let seq = match seq.0 {
            Ok(v) => v,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        let seq_n: u64 = match seq.trim().parse() {
            Ok(n) => n,
            Err(_) => {
                return NatsOpOutcome::Err(BindingFailure::Range(
                    "JetStream getMsg seq must be a non-negative integer",
                ));
            }
        };
        let client = match get_nats_client(&state, rid) {
            Ok(c) => c,
            Err(e) => return NatsOpOutcome::Err(e),
        };
        match client.jetstream().get_msg(&stream, seq_n).await {
            Ok(v) => NatsOpOutcome::Json(v),
            Err(e) => NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e)),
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
        if let Some(res) = taken
            && let Err(e) = res.client.close().await
        {
            return NatsOpOutcome::Err(BindingFailure::from_core("VAEL_NATS", e));
        }
        NatsOpOutcome::Unit
    }

    #[op2(fast)]
    fn op_vael_nats_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
        value.is_proxy()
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
            op_vael_nats_wait_closed,
            op_vael_nats_last_error,
            op_vael_nats_js_delete_consumer,
            op_vael_nats_js_get_msg,
            op_vael_nats_is_proxy,
        ],
        docs = "Opt-in async NATS + JetStream host ops for `vael:nats`."
    );
}

#[cfg(feature = "vael-nats")]
pub(crate) use nats_ops::vaeljs_nats;

#[cfg(feature = "vael-nats")]
pub(crate) const NATS_IMPL_SOURCE: &str = r#"const nats = (() => {
    // Bootstrap-captured intrinsics only (see the Redis facade header):
    // `ops`, `freeze`, `defineProperty`, ctors, and the raw Fn captures
    // all arrive through the frozen vaelEnv factory bag.
    const reflectApply = bootstrapReflectApply;
    // `promiseCtor`, `setCtor`, and `weakMapCtor` are bootstrap-captured
    // from the frozen vaelEnv bag by the lazy factory wrapper;
    // `weakMapGet/Set/Delete` likewise. Subscription internals live
    // ONLY in the closure-private `subInternals` WeakMap below —
    // never on a discoverable (Symbol) property of the frozen
    // subscription object, so user code can never find or call
    // `clearPump()` etc.
    const objectDefineProperty = defineProperty;
    const objectGetOwnPropertyDescriptor = getOwnPropertyDescriptorFn;
    const subInternals = new weakMapCtor();
    const setAdd = setAddFn;
    const setDelete = setDeleteFn;
    const setClear = setClearFn;
    const setForEach = setForEachFn;
    const getOwnPropertyDescriptor = getOwnPropertyDescriptorFn;
    const errorCtor = Error;
    const typeErrorCtor = TypeError;
    const rangeErrorCtor = RangeError;
    const jsonParse = primordials.jsonParse;
    const stringCtor = String;
    const mathMin = primordials.mathMin;
    const arrayMap = arrayMapFn;
    const arrayPush = arrayPushFn;
    const hasOwn = objectHasOwnFn;
    const objectKeys = objectKeysFn;
    const arrayShift = arrayShiftFn;
    // `objectCreate` is the bootstrap-captured value destructured
    // from the frozen vaelEnv bag by the lazy factory wrapper.
    const finalizationRegistryCtor = typeof FinalizationRegistry === "function" ? FinalizationRegistry : null;
    const finalizationRegistryRegister = finalizationRegistryRegisterFn;
    const finalizationRegistryUnregister = finalizationRegistryUnregisterFn;
    const asyncDispose = typeof primordials.symbolAsyncDispose === "symbol" ? primordials.symbolAsyncDispose : null;
    const asyncIteratorSym = typeof Symbol.asyncIterator === "symbol" ? Symbol.asyncIterator : null;
    class NatsError extends errorCtor {
        constructor(code, message) {
            super(message);
            defineProperty(this, "name", { __proto__: null, value: "NatsError", writable: true, enumerable: false, configurable: true });
            defineProperty(this, "code", { __proto__: null, value: code, writable: true, enumerable: true, configurable: true });
        }
    }
    function errorFromResponse(res) {
        if (res && res.name === "TypeError") return new typeErrorCtor(res.message);
        if (res && res.name === "RangeError") return new rangeErrorCtor(res.message);
        return new NatsError(res ? res.code : "VAEL_NATS_IO", res ? res.message : "NATS operation failed");
    }
    function unwrap(res) {
        if (res && res.ok) return res.value;
        throw errorFromResponse(res);
    }
    function attachDispose(obj, fn) {
        if (asyncDispose !== null) {
            defineProperty(obj, asyncDispose, { __proto__: null, value: fn, enumerable: false, writable: false, configurable: false });
        }
        return freeze(obj);
    }
    // Null-prototype copy of a handle literal (see the Redis facade):
    // no prototype means no `then`, so returning the handle from an
    // `async function` can never consult a poisoned
    // `Object.prototype.then` after native acquisition.
    function nullProtoHandle(obj) {
        const out = objectCreate(null);
        const ks = objectKeys(obj);
        for (let i = 0; i < ks.length; i++) {
            objectDefineProperty(out, ks[i], { __proto__: null, value: obj[ks[i]], enumerable: true, writable: true, configurable: true });
        }
        return out;
    }
    // Species-free indexed settlement (see the Redis facade): all
    // promises in `arr` are already started; `await` never consults
    // `constructor`/`Symbol.species`.
    async function settleAllIndexed(arr) {
        for (let i = 0; i < arr.length; i++) {
            try { await arr[i]; } catch {}
        }
    }
    // Own-data reads only: rejects accessor properties and never walks
    // the prototype chain or invokes getters on the options object.
    function ownDataValue(obj, key) {
        if (typeof ops.op_vael_nats_is_proxy === "function" && ops.op_vael_nats_is_proxy(obj)) {
            throw new typeErrorCtor("options properties must be data properties");
        }
        const d = getOwnPropertyDescriptor(obj, key);
        if (!d) return undefined;
        if (!reflectApply(hasOwn, d, ["value"])) throw new typeErrorCtor("options properties must be data properties");
        return d.value;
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
            json() { return jsonParse(unwrap(ops.op_vael_nats_decode_utf8(raw.data))); },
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
        return freeze(nullProtoHandle(msg));
    }
    async function connect(options) {
        const res = await ops.op_vael_nats_connect(options);
        if (!res || !res.ok) unwrap(res);
        const rid = res.id;
        // Post-open setup wrapped: any throw during facade
        // construction releases the newly opened native connection.
        try {
        let closed = false;
        let selfObj = null;
        const activeSubs = new setCtor();
        const registry = finalizationRegistryCtor !== null
            ? new finalizationRegistryCtor((held) => {
                try {
                    if (held && held.kind === "client") ops.op_vael_nats_close(held.rid);
                    else if (held && held.kind === "sub") ops.op_vael_nats_sub_unsubscribe(held.rid);
                } catch {}
            })
            : null;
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
            let lastError = null;
            let settleResolve;
            let settleReject;
            let closedPromise;
            try {
                closedPromise = new promiseCtor((resolve, reject) => {
                    settleResolve = resolve;
                    settleReject = reject;
                });
                // Species-free swallow via async/await (R8).
            (async () => { try { await closedPromise; } catch {} })();
            } catch (setupErr) {
                try { ops.op_vael_nats_sub_unsubscribe(subRid); } catch {}
                throw setupErr;
            }
            // Callback-consumer pump tracking (set via the internal
            // recorder): unsubscribe must not resolve `closed` while a
            // handler is still in flight — the pump settles it instead.
            let pumpPromise = null;
            let handlerDepth = 0;
            // True only during the SYNCHRONOUS portion of this sub's own
            // onMessage invocation (set by the pump around the call,
            // cleared as soon as the handler returns a promise). A
            // unsubscribe() issued from that synchronous portion is a
            // true self-reentrant call; an external call while a handler
            // is suspended/running sees false and awaits the pump.
            let inHandlerSync = false;
            // nativeUnsubscribe: idempotent ONE-SHOT native teardown.
            // Sets `unsubbed`, unregisters the finalization token, drops
            // this sub from `activeSubs`, and caches/returns the single
            // native-unsubscribe promise. It NEVER awaits the pump, so
            // the pump's finally (and handlerSub) can call it directly
            // without any self-await deadlock.
            let nativeUnsubPromise = null;
            function nativeUnsubscribe() {
                if (nativeUnsubPromise) return nativeUnsubPromise;
                unsubbed = true;
                reflectApply(setDelete, activeSubs, [nativeUnsubscribe]);
                if (registry && subObjRef.obj) reflectApply(finalizationRegistryUnregister, registry, [subObjRef.obj]);
                nativeUnsubPromise = (async () => {
                    try {
                        await ops.op_vael_nats_sub_unsubscribe(subRid);
                    } finally {
                        // No active pump (plain subscription): settle
                        // `closed` here so it can never hang after
                        // `nc.close()`/`nc.drain()` invoke this native
                        // teardown directly. With a pump, the pump
                        // finally settles `closed` after the handler.
                        if (!pumpPromise && typeof settleResolve === "function") settleResolve();
                    }
                })();
                // Species-free swallow via async/await (R8).
                (async () => { try { await nativeUnsubPromise; } catch {} })();
                return nativeUnsubPromise;
            }
            // handlerSub.unsubscribe(): the deadlock-free self-unsubscribe
            // handed to onMessage as its second argument. Calls ONLY the
            // native teardown — never awaits the pump (the pump is
            // awaiting this handler, so awaiting it here would deadlock
            // for both sync and async handlers).
            async function handlerUnsubscribe() {
                await nativeUnsubscribe();
            }
            async function unsubscribe() {
                if (inHandlerSync) {
                    // Synchronous self-call from inside onMessage: only
                    // the native teardown; the pump settles `closed`
                    // after the handler outcome is known.
                    await nativeUnsubscribe();
                    return;
                }
                // External callers ALWAYS run the (cached) native
                // teardown AND THEN await the pump — never an early
                // return just because `unsubbed` is already true, so
                // concurrent external unsubscribe() calls both wait
                // until any in-flight handler finishes.
                await nativeUnsubscribe();
                if (pumpPromise) {
                    try { await pumpPromise; } catch {}
                }
                settleResolve();
            }
            async function next() {
                if (unsubbed || closed) return null;
                let raw;
                try {
                    raw = unwrap(await ops.op_vael_nats_sub_next(subRid));
                } catch (e) {
                    lastError = e;
                    // Reject BEFORE the native teardown: its settle
                    // handler resolves `closed` when no pump is active,
                    // and first-settlement wins — the read error must
                    // remain the `closed` outcome.
                    settleReject(e);
                    try { await nativeUnsubscribe(); } catch {}
                    throw e;
                }
                // Suppression: unsubscribe() began while this read was
                // pending — never dispatch a new onMessage for it.
                if (unsubbed || closed) return null;
                if (raw === null) {
                    // Keep `pumpPromise` registered until the pump's
                    // finally completes (never clear it early on EOF):
                    // settle inline here via the native teardown WITHOUT
                    // calling public unsubscribe(), which would
                    // self-deadlock awaiting the pump whose await this
                    // next() call currently is.
                    try { await nativeUnsubscribe(); } catch {}
                    settleResolve();
                    return null;
                }
                return decorateMsg(raw, rid);
            }
            // `activeSubs` tracks `nativeUnsubscribe` (NOT the
            // pump-joining public `unsubscribe`): connection
            // close()/drain() invoke it directly, so they never
            // deadlock on a currently-executing handler pump.
            // Post-open setup below is wrapped: any throw releases
            // the fresh native subscription.
            let activeEntry = null;
            // Declared at FUNCTION scope (outside the try block):
            // `nativeUnsubscribe` above closes over `subObjRef`, so
            // it must not be block-scoped to the setup try.
            const subObjRef = { obj: null };
            const handlerSubRef = { obj: null };
            try {
            activeEntry = nativeUnsubscribe;
            reflectApply(setAdd, activeSubs, [nativeUnsubscribe]);
            // Pump controls live ONLY in this object, stored in the
            // closure-private `subInternals` WeakMap (keyed by the
            // frozen handles below) — never discoverable from user
            // code via any property of the subscription object.
            const internalControls = {
                recordError(e) {
                    lastError = e;
                    settleReject(e);
                },
                resolveClosed() {
                    settleResolve();
                },
                setPump(p) {
                    pumpPromise = p;
                },
                clearPump() {
                    pumpPromise = null;
                },
                enterHandler() {
                    handlerDepth++;
                    inHandlerSync = true;
                },
                exitHandlerSync() {
                    inHandlerSync = false;
                },
                exitHandler() {
                    handlerDepth--;
                },
                isUnsubbed() {
                    return unsubbed || closed;
                },
                nativeUnsubscribe() {
                    return nativeUnsubscribe();
                },
                handlerSub() {
                    return handlerSubRef.obj;
                },
            };
            const subObj = nullProtoHandle({ next, unsubscribe, closed: closedPromise });
            defineProperty(subObj, "lastError", { __proto__: null, get() { return lastError; }, enumerable: true, configurable: false });
            if (asyncIteratorSym !== null) {
                defineProperty(subObj, asyncIteratorSym, {
                    __proto__: null,
                    value() {
                        return nullProtoHandle({
                            async next() {
                                const val = await next();
                                // Null-prototype result (R8): a poisoned
                                // `Object.prototype.then` can never
                                // intercept `next()` after dequeue.
                                return val === null ? nullProtoHandle({ value: undefined, done: true }) : nullProtoHandle({ value: val, done: false });
                            },
                            async return() {
                                await unsubscribe();
                                return nullProtoHandle({ value: undefined, done: true });
                            },
                        });
                    },
                    enumerable: false,
                    configurable: true,
                });
            }
            subObjRef.obj = subObj;
            const frozenSub = attachDispose(subObj, unsubscribe);
            subObjRef.obj = frozenSub;
            const handlerSubObj = nullProtoHandle({ unsubscribe: handlerUnsubscribe, closed: closedPromise });
            defineProperty(handlerSubObj, "lastError", { __proto__: null, get() { return lastError; }, enumerable: true, configurable: false });
            handlerSubRef.obj = freeze(handlerSubObj);
            // Private WeakMap registration (bootstrap-captured
            // weakMapSet): the ONLY place pump controls exist.
            weakMapSet(subInternals, frozenSub, internalControls);
            weakMapSet(subInternals, handlerSubRef.obj, internalControls);
            if (registry) reflectApply(finalizationRegistryRegister, registry, [frozenSub, { kind: "sub", rid: subRid }, frozenSub]);
            return frozenSub;
            } catch (setupErr) {
                if (activeEntry !== null) {
                    try { reflectApply(setDelete, activeSubs, [activeEntry]); } catch {}
                }
                try { ops.op_vael_nats_sub_unsubscribe(subRid); } catch {}
                throw setupErr;
            }
        }
        async function consume(subject, onMessage, opts) {
            ensureOpen();
            if (typeof onMessage !== "function") throw new typeErrorCtor("onMessage must be a function");
            const sub = subscribe(subject, opts);
            const internal = weakMapGet(subInternals, sub);
            // Pump creation/registration is guarded: any failure
            // tears the fresh native subscription down instead of
            // leaking it untracked.
            try {
            const pump = (async () => {
                let handlerError = null;
                let hasHandlerError = false;
                try {
                    while (true) {
                        const msg = await sub.next();
                        if (msg === null) break;
                        // Re-check right after next() resumes, BEFORE
                        // dispatch: an unsubscribe initiated during the
                        // microtask boundary suppresses this delivery.
                        if (internal && internal.isUnsubbed()) break;
                        if (internal) internal.enterHandler();
                        try {
                            // Synchronous portion only: unsubscribe()
                            // called directly by the handler here is
                            // self-reentrant; once the handler suspends
                            // at its first await the sync flag drops and
                            // external callers await the pump normally.
                            let handlerPromise = onMessage(msg, internal ? internal.handlerSub() : undefined);
                            if (internal) internal.exitHandlerSync();
                            await handlerPromise;
                        } catch (e) {
                            handlerError = e;
                            hasHandlerError = true;
                            break;
                        } finally {
                            if (internal) internal.exitHandlerSync();
                            if (internal) internal.exitHandler();
                        }
                    }
                } catch (e) {
                    // next()/connection errors are already recorded by
                    // subscribe(); still surface them here if unset.
                    if (!hasHandlerError) {
                        handlerError = e;
                        hasHandlerError = true;
                    }
                } finally {
                    // Settle `closed` from the pump outcome before any
                    // unsubscribe() awaiting us can resolve it cleanly:
                    // handler errors reject (and record lastError);
                    // clean ends resolve only here, after the handler.
                    // The pump reference is KEPT until this finally has
                    // fully completed (cleared last, below).
                    if (hasHandlerError) {
                        if (internal) internal.recordError(handlerError);
                    } else if (internal) {
                        internal.resolveClosed();
                    }
                    // Native teardown DIRECTLY (never public
                    // unsubscribe()): awaiting the public form here
                    // would self-deadlock on pumpPromise when the
                    // handler threw.
                    if (internal) {
                        try { await internal.nativeUnsubscribe(); } catch {}
                    }
                    if (internal) internal.clearPump();
                }
            })();
            // Attach a catch handler without calling `.then` on the
            // pump promise: an `async` wrapper + `await` settles
            // without consulting `Symbol.species`.
            (async () => { try { await pump; } catch {} })();
            if (internal) internal.setPump(pump);
            return sub;
            } catch (err) {
                try { await internal.nativeUnsubscribe(); } catch {}
                throw err;
            }
        }
        async function flush() {
            ensureOpen();
            unwrap(await ops.op_vael_nats_flush(rid));
        }
        async function ping() {
            await flush();
        }
        // Internal raw fetch (R9): resolves a null-prototype
        // `{ items }` handle, NEVER an ordinary Array, so
        // `await fetchMessagesRaw(...)` inside consume()'s next()
        // can never trigger an Object.prototype.then lookup on the
        // intermediate batch promise. Public fetch() unwraps `.items`.
        async function fetchMessagesRaw(stream, consumer, opts) {
            ensureOpen();
            const rawList = unwrap(await ops.op_vael_nats_js_fetch(rid, [stream, consumer, opts]));
            return nullProtoHandle({ items: reflectApply(arrayMap, rawList, [(m) => decorateMsg(m, rid)]) });
        }
        function jetstream() {
            ensureOpen();
            return freeze(nullProtoHandle({
                async publish(subject, payload, opts) {
                    ensureOpen();
                    return unwrap(await ops.op_vael_nats_js_publish(rid, [subject, payload, opts]));
                },
                async streamInfo(stream) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new typeErrorCtor("stream must be a string");
                    return unwrap(await ops.op_vael_nats_js_stream_info(rid, stream));
                },
                async createStream(config) {
                    ensureOpen();
                    return unwrap(await ops.op_vael_nats_js_create_stream(rid, config));
                },
                async deleteStream(stream) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new typeErrorCtor("stream must be a string");
                    return unwrap(await ops.op_vael_nats_js_delete_stream(rid, stream));
                },
                async createConsumer(stream, config) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new typeErrorCtor("stream must be a string");
                    return unwrap(await ops.op_vael_nats_js_create_consumer(rid, stream, config));
                },
                async deleteConsumer(stream, consumer) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new typeErrorCtor("stream must be a string");
                    if (typeof consumer !== "string") throw new typeErrorCtor("consumer must be a string");
                    return unwrap(await ops.op_vael_nats_js_delete_consumer(rid, stream, consumer));
                },
                async getMsg(stream, seq) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new typeErrorCtor("stream must be a string");
                    if (typeof seq !== "number" || !Number.isInteger(seq) || seq < 0) throw new typeErrorCtor("seq must be a non-negative integer");
                    return unwrap(await ops.op_vael_nats_js_get_msg(rid, stream, stringCtor(seq)));
                },
                async fetch(stream, consumer, opts) {
                    const res = await fetchMessagesRaw(stream, consumer, opts);
                    return res.items;
                },
                consume(stream, consumer, opts) {
                    ensureOpen();
                    if (typeof stream !== "string") throw new typeErrorCtor("stream must be a string");
                    if (typeof consumer !== "string") throw new typeErrorCtor("consumer must be a string");
                    const o = opts === undefined || opts === null ? {} : opts;
                    if (typeof o !== "object") throw new typeErrorCtor("consume options must be an object");
                    const batchSizeRaw = ownDataValue(o, "batchSize");
                    const expiresMsRaw = ownDataValue(o, "expiresMs");
                    const maxRaw = ownDataValue(o, "max");
                    const batchSize = batchSizeRaw === undefined ? 10 : batchSizeRaw;
                    const expiresMs = expiresMsRaw === undefined ? 5000 : expiresMsRaw;
                    const maxTotal = maxRaw === undefined || maxRaw === null ? null : maxRaw;
                    if (typeof batchSize !== "number" || !Number.isInteger(batchSize) || batchSize < 1 || batchSize > 10000) throw new rangeErrorCtor("batchSize must be between 1 and 10000");
                    let remaining = maxTotal;
                    let buffer = [];
                    let finished = false;
                    const iterator = nullProtoHandle({
                        async next() {
                            if (finished) return nullProtoHandle({ value: undefined, done: true });
                            while (buffer.length === 0) {
                                if (finished) return nullProtoHandle({ value: undefined, done: true });
                                const want = remaining === null ? batchSize : mathMin(batchSize, remaining);
                                if (want <= 0) { finished = true; return nullProtoHandle({ value: undefined, done: true }); }
                                const batchRes = await fetchMessagesRaw(stream, consumer, { maxMessages: want, expiresMs });
                                // Disposed while awaiting: never yield or
                                // launch another fetch from this iterator.
                                if (finished) { buffer = []; return nullProtoHandle({ value: undefined, done: true }); }
                                const batch = batchRes.items;
                                if (batch.length === 0) continue;
                                for (let bi = 0; bi < batch.length; bi++) reflectApply(arrayPush, buffer, [batch[bi]]);
                            }
                            if (finished) return nullProtoHandle({ value: undefined, done: true });
                            const value = reflectApply(arrayShift, buffer, []);
                            if (remaining !== null) {
                                remaining -= 1;
                                if (remaining <= 0) finished = true;
                            }
                            return nullProtoHandle({ value, done: false });
                        },
                        async return() {
                            finished = true;
                            buffer = [];
                            return nullProtoHandle({ value: undefined, done: true });
                        },
                    });
                    if (asyncIteratorSym !== null) {
                        defineProperty(iterator, asyncIteratorSym, {
                            __proto__: null,
                            value() { return iterator; },
                            enumerable: false,
                            configurable: true,
                        });
                    }
                    if (asyncDispose !== null) {
                        defineProperty(iterator, asyncDispose, {
                            __proto__: null,
                            value: async () => { await iterator.return(); },
                            enumerable: false,
                            writable: false,
                            configurable: false,
                        });
                    }
                    return freeze(iterator);
                },
            }));
        }
        function lastError() {
            const res = ops.op_vael_nats_last_error(rid);
            if (res && res.ok && res.value) return new NatsError(res.value.code, res.value.message);
            return null;
        }
        async function waitClosed() {
            unwrap(await ops.op_vael_nats_wait_closed(rid));
        }
        // `activeSubs` holds `nativeUnsubscribe` functions (never
        // the pump-joining public `unsubscribe`), so close()/drain()
        // invoked from INSIDE an active consume() handler — even
        // after an `await` in that handler — run the native
        // teardown immediately and settle iterator-free without
        // awaiting the pump that is awaiting the handler.
        async function close() {
            if (closed) return;
            closed = true;
            try {
                if (registry && selfObj) reflectApply(finalizationRegistryUnregister, registry, [selfObj]);
                const subs = [];
                let subIdx = 0;
                reflectApply(setForEach, activeSubs, [(fn) => { objectDefineProperty(subs, stringCtor(subIdx++), { __proto__: null, value: fn, enumerable: true, writable: true, configurable: true }); }]);
                reflectApply(setClear, activeSubs, []);
                const calls = [];
                let callIdx = 0;
                for (let i = 0; i < subs.length; i++) {
                    let p;
                    try { p = subs[i](); } catch (invokeErr) { p = new promiseCtor((resolve, reject) => reject(invokeErr)); }
                    objectDefineProperty(calls, stringCtor(callIdx++), { __proto__: null, value: p, enumerable: true, writable: true, configurable: true });
                }
                await settleAllIndexed(calls);
            } finally {
                unwrap(await ops.op_vael_nats_close(rid));
            }
        }
        async function drain() {
            ensureOpen();
            // Flush pending outbound messages first.
            await flush();
            if (closed) return;
            closed = true;
            try {
                if (registry && selfObj) reflectApply(finalizationRegistryUnregister, registry, [selfObj]);
                // nativeUnsubscribe on every active subscription:
                // closes the native subscriptions immediately
                // without deadlocking on any currently-executing
                // handler pump (safe from inside a consume handler).
                const subs = [];
                let subIdx = 0;
                reflectApply(setForEach, activeSubs, [(fn) => { objectDefineProperty(subs, stringCtor(subIdx++), { __proto__: null, value: fn, enumerable: true, writable: true, configurable: true }); }]);
                reflectApply(setClear, activeSubs, []);
                const calls = [];
                let callIdx = 0;
                for (let i = 0; i < subs.length; i++) {
                    let p;
                    try { p = subs[i](); } catch (invokeErr) { p = new promiseCtor((resolve, reject) => reject(invokeErr)); }
                    objectDefineProperty(calls, stringCtor(callIdx++), { __proto__: null, value: p, enumerable: true, writable: true, configurable: true });
                }
                await settleAllIndexed(calls);
            } finally {
                // Close the native connection cleanly.
                unwrap(await ops.op_vael_nats_close(rid));
            }
        }
        selfObj = attachDispose(nullProtoHandle({
            publish, request, subscribe, consume, flush, ping, jetstream,
            drain, close, lastError, closed: waitClosed,
        }), close);
        if (registry) reflectApply(finalizationRegistryRegister, registry, [selfObj, { kind: "client", rid }, selfObj]);
        return selfObj;
        } catch (setupErr) {
            try { await ops.op_vael_nats_close(rid); } catch {}
            throw setupErr;
        }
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
        channel_rid: ResourceId,
        tag: String,
        counts: Arc<MessagingCounts>,
    }

    impl Drop for AmqpConsumerResource {
        fn drop(&mut self) {
            self.counts.amqp_consumers.fetch_sub(1, Ordering::AcqRel);
        }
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
            if value.is_string() {
                Ok(Self(parse_amqp_url(scope, value)))
            } else {
                Ok(Self(parse_amqp_config(scope, value)))
            }
        }
    }

    fn parse_amqp_url(
        scope: &v8::PinScope<'_, '_>,
        value: v8::Local<'_, v8::Value>,
    ) -> Result<AmqpConfig, BindingFailure> {
        let url = required_string(scope, value, 4096, "connect URL must be a string")?;
        let (scheme, rest) = url
            .split_once("://")
            .ok_or(BindingFailure::Type("invalid AMQP URL"))?;
        let tls = match scheme {
            "amqp" => false,
            "amqps" => true,
            _ => {
                return Err(BindingFailure::Type(
                    "AMQP URL scheme must be amqp or amqps",
                ));
            }
        };
        if rest.contains('?') || rest.contains('#') {
            return Err(BindingFailure::Type(
                "AMQP URL must not contain query or fragment",
            ));
        }
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (user, pass, host, port) = split_url_authority(authority)?;
        let vhost = if path.is_empty() || path == "/" {
            "/".to_owned()
        } else {
            let raw = path.strip_prefix('/').unwrap_or(path);
            if raw.contains('/') {
                return Err(BindingFailure::Type("invalid AMQP URL vhost"));
            }
            percent_decode(raw)?
        };
        Ok(AmqpConfig {
            host,
            port: port.unwrap_or(if tls {
                DEFAULT_AMQPS_PORT
            } else {
                DEFAULT_AMQP_PORT
            }),
            vhost,
            username: user.unwrap_or_else(|| "guest".to_owned()),
            password: Zeroizing::new(pass.unwrap_or_else(|| "guest".to_owned())),
            tls,
            ..Default::default()
        })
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
            other => {
                if apply_tls_option(s, &mut cfg.tls_options, other, val)? {
                    Ok(())
                } else {
                    Err(BindingFailure::Type("unknown AMQP connect option"))
                }
            }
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
        budget: &mut (usize, usize),
    ) -> Result<AmqpFieldValue, BindingFailure> {
        if depth >= MAX_FIELD_TABLE_DEPTH {
            return Err(BindingFailure::Range(
                "AMQP field table exceeds maximum depth of 16",
            ));
        }
        if budget.0 == 0 {
            return Err(BindingFailure::Range(
                "AMQP field table exceeds maximum element budget",
            ));
        }
        budget.0 -= 1;
        if val.is_proxy() {
            return Err(BindingFailure::Type(
                "AMQP field values must not be Proxies",
            ));
        }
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
            // Check the remaining cumulative byte budget BEFORE copying.
            if s.utf8_length(scope) > budget.1 {
                return Err(BindingFailure::Range(
                    "AMQP field table exceeds cumulative byte budget",
                ));
            }
            let copied = copy_v8_string(scope, s, MAX_FRAME_BYTES)?.into_bytes();
            // Cumulative byte budget: aliased strings cannot amplify.
            budget.1 = budget
                .1
                .checked_sub(copied.len())
                .ok_or(BindingFailure::Range(
                    "AMQP field table exceeds cumulative byte budget",
                ))?;
            return Ok(AmqpFieldValue::LongString(copied));
        }
        if val.is_uint8_array() {
            // Check the remaining cumulative byte budget BEFORE copying.
            if let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(val)
                && view.byte_length() > budget.1
            {
                return Err(BindingFailure::Range(
                    "AMQP field table exceeds cumulative byte budget",
                ));
            }
            let bytes = read_uint8_array(scope, val, MAX_FRAME_BYTES)?;
            budget.1 = budget
                .1
                .checked_sub(bytes.len())
                .ok_or(BindingFailure::Range(
                    "AMQP field table exceeds cumulative byte budget",
                ))?;
            return Ok(AmqpFieldValue::LongString(bytes));
        }
        if val.is_array() {
            let elems = read_array_own(scope, val, MAX_AMQP_FIELD_ELEMENTS)?;
            if elems.len() > budget.0 {
                return Err(BindingFailure::Range(
                    "AMQP field array exceeds maximum element budget",
                ));
            }
            let mut items = Vec::with_capacity(elems.len().min(128));
            for elem in elems {
                items.push(v8_to_amqp_field(scope, elem, depth + 1, budget)?);
            }
            return Ok(AmqpFieldValue::Array(items));
        }
        let mut entries = Vec::new();
        parse_plain_object(scope, val, |s, k, v| {
            budget.1 = budget.1.checked_sub(k.len()).ok_or(BindingFailure::Range(
                "AMQP field table exceeds cumulative byte budget",
            ))?;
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
        let mut budget = (MAX_AMQP_FIELD_ELEMENTS, MAX_FRAME_BYTES);
        parse_plain_object(scope, val, |s, k, v| {
            if k.len() > 255 {
                return Err(BindingFailure::Range(
                    "AMQP field table key exceeds 255 bytes",
                ));
            }
            // Root-level keys charge the cumulative byte budget too
            // (nested table keys already did).
            budget.1 = budget.1.checked_sub(k.len()).ok_or(BindingFailure::Range(
                "AMQP field table exceeds cumulative byte budget",
            ))?;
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
            AmqpFieldValue::U64(v) => {
                if v <= MAX_SAFE_INTEGER_I64 as u64 {
                    Some(v8::Number::new(scope, v as f64).into())
                } else {
                    Some(v8::BigInt::new_from_u64(scope, v).into())
                }
            }
            AmqpFieldValue::Timestamp(ts) => Some(v8::Number::new(scope, ts as f64).into()),
            AmqpFieldValue::Table(entries) => {
                let obj = response(scope);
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
                    arr.create_data_property(scope, idx_key(scope, i as u32), jv);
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
                        "nowait" | "noWait" => {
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
                        "nowait" | "noWait" => {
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
                        "nowait" | "noWait" => {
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
                        "nowait" | "noWait" => {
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

    type AmqpPublishArgs = (String, String, Vec<u8>, bool, bool, BasicProperties, bool);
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
                let mut confirm = false;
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
                        "confirm" => {
                            if !v.is_undefined() {
                                confirm = require_bool(v, "confirm must be a boolean")?;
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
                                    255,
                                    "priority must be an integer",
                                    "priority must be between 0 and 255",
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
                Ok((ex, rk, content, mandatory, immediate, props, confirm))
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
                let mut opts = ConsumeOptions {
                    prefetch_count: 100,
                    ..Default::default()
                };
                if let Some(o) = arr.get_index(scope, 1)
                    && !o.is_undefined()
                {
                    parse_plain_object(scope, o, |s, k, v| match k {
                        "prefetchCount" => {
                            if !v.is_undefined() {
                                opts.prefetch_count = require_u64_in_range(
                                    v,
                                    0,
                                    65535,
                                    "prefetchCount must be an integer",
                                    "prefetchCount must be between 0 and 65535",
                                )? as u16;
                            }
                            Ok(())
                        }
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
        MessageCount(Option<u32>),
        Deliveries(Vec<AmqpDelivery>),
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
        let obj = response(scope);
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
        let props_obj = response(scope);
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
            let h_obj = response(scope);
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
        if d.returned {
            set(scope, obj, "returned", v8::Boolean::new(scope, true).into());
            if let Some(code) = d.reply_code {
                set(
                    scope,
                    obj,
                    "replyCode",
                    v8::Number::new(scope, f64::from(code)).into(),
                );
            }
        }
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
                    let v = response(scope);
                    match &ok.queue {
                        Some(q) => {
                            if let Some(qs) = v8::String::new(scope, q) {
                                set(scope, v, "queue", qs.into());
                            }
                        }
                        None => set(scope, v, "queue", v8::null(scope).into()),
                    }
                    match ok.message_count {
                        Some(n) => set(
                            scope,
                            v,
                            "messageCount",
                            v8::Number::new(scope, f64::from(n)).into(),
                        ),
                        None => set(scope, v, "messageCount", v8::null(scope).into()),
                    }
                    match ok.consumer_count {
                        Some(n) => set(
                            scope,
                            v,
                            "consumerCount",
                            v8::Number::new(scope, f64::from(n)).into(),
                        ),
                        None => set(scope, v, "consumerCount", v8::null(scope).into()),
                    }
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", v.into());
                }
                Self::MessageCount(n) => {
                    let v = response(scope);
                    match n {
                        Some(n) => set(
                            scope,
                            v,
                            "messageCount",
                            v8::Number::new(scope, f64::from(n)).into(),
                        ),
                        None => set(scope, v, "messageCount", v8::null(scope).into()),
                    }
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
                Self::Deliveries(ds) => {
                    let arr = v8::Array::new(scope, ds.len() as i32);
                    for (i, d) in ds.into_iter().enumerate() {
                        if let Some(js) = delivery_to_v8(scope, d) {
                            arr.create_data_property(scope, idx_key(scope, i as u32), js.into());
                        }
                    }
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", arr.into());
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
        let (ex, rk, content, mandatory, immediate, props, confirm) = match input.0 {
            Ok(v) => v,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        let res = if confirm {
            ch.publish_confirmed(&ex, &rk, &content, mandatory, immediate, props)
                .await
        } else {
            ch.publish(&ex, &rk, &content, mandatory, immediate, props)
                .await
        };
        match res {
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
        let counts = get_counts(&state);
        if !try_reserve_handle(&counts.amqp_consumers, MAX_OPEN_AMQP_CONSUMERS) {
            return AmqpOpOutcome::Err(BindingFailure::core_static(
                "VAEL_AMQP",
                "LIMIT",
                "maximum open AMQP consumers per isolate reached",
            ));
        }
        match ch.consume(&queue, opts).await {
            Ok((consumer_tag, consumer)) => {
                let tag_clone = consumer_tag.clone();
                let consumer_rid = state.borrow_mut().resource_table.add(AmqpConsumerResource {
                    consumer: Arc::new(consumer),
                    channel_rid: ch_rid,
                    tag: tag_clone,
                    counts,
                });
                AmqpOpOutcome::ConsumeStarted {
                    consumer_tag,
                    consumer_rid,
                }
            }
            Err(e) => {
                counts.amqp_consumers.fetch_sub(1, Ordering::AcqRel);
                AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e))
            }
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
        match consumer.next().await {
            Ok(opt) => AmqpOpOutcome::Delivery(opt.map(Box::new)),
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_consumer_close(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
        #[smi] consumer_rid: ResourceId,
    ) -> AmqpOpOutcome {
        let taken = state
            .borrow_mut()
            .resource_table
            .take::<AmqpConsumerResource>(consumer_rid)
            .ok();
        if let Some(res) = taken {
            // Stop broker deliveries and free the registry slot even when
            // the JS pump ended without an explicit cancel — but ONLY
            // when this resource's own registration is still the channel
            // slot for its tag (stale-cleanup guard: never cancel a
            // replacement consumer sharing the same tag).
            let _ = ch_rid;
            if let Ok(ch) = get_amqp_channel(&state, res.channel_rid) {
                let _ = ch.cancel_nowait_if_current(&res.tag, &res.consumer).await;
            }
        }
        AmqpOpOutcome::Unit
    }

    /// Releases a consumer resource WITHOUT any broker frame: used by
    /// stale JS cleanup paths whose consumer generation was already
    /// replaced. Dropping the resource frees its isolate handle count.
    #[op2]
    async fn op_vael_amqp_consumer_release(
        state: Rc<RefCell<OpState>>,
        #[smi] consumer_rid: ResourceId,
    ) -> AmqpOpOutcome {
        let _ = state
            .borrow_mut()
            .resource_table
            .take::<AmqpConsumerResource>(consumer_rid);
        AmqpOpOutcome::Unit
    }

    #[op2(fast)]
    fn op_vael_amqp_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
        value.is_proxy()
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
    async fn op_vael_amqp_confirm_select(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.confirm_select().await {
            Ok(()) => AmqpOpOutcome::Unit,
            Err(e) => AmqpOpOutcome::Err(BindingFailure::from_core("VAEL_AMQP", e)),
        }
    }

    #[op2]
    async fn op_vael_amqp_take_returns(
        state: Rc<RefCell<OpState>>,
        #[smi] ch_rid: ResourceId,
    ) -> AmqpOpOutcome {
        if let Err(e) = ensure_tokio_runtime("VAEL_AMQP") {
            return AmqpOpOutcome::Err(e);
        }
        let ch = match get_amqp_channel(&state, ch_rid) {
            Ok(c) => c,
            Err(e) => return AmqpOpOutcome::Err(e),
        };
        match ch.take_returns().await {
            Ok(ds) => AmqpOpOutcome::Deliveries(ds),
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
            op_vael_amqp_confirm_select,
            op_vael_amqp_take_returns,
            op_vael_amqp_consumer_release,
            op_vael_amqp_is_proxy,
        ],
        docs = "Opt-in async AMQP 0-9-1 host ops for `vael:amqp`."
    );
}

#[cfg(feature = "vael-amqp")]
pub(crate) use amqp_ops::vaeljs_amqp;

#[cfg(feature = "vael-amqp")]
pub(crate) const AMQP_IMPL_SOURCE: &str = r#"const amqp = (() => {
    // Bootstrap-captured intrinsics only (see the Redis facade header).
    const reflectApply = bootstrapReflectApply;
    // `promiseCtor`/`setCtor` are bootstrap-captured from the frozen
    // vaelEnv bag by the lazy factory wrapper (never live globals).
    const objectDefineProperty = defineProperty;
    const objectGetOwnPropertyDescriptor = getOwnPropertyDescriptorFn;
    // `objectCreate`/`objectGetPrototypeOf`/`objectProto` are the
    // bootstrap-captured values destructured from the frozen vaelEnv
    // bag by the lazy factory wrapper.
    const mapCtor = Map;
    const setAdd = setAddFn;
    const setDelete = setDeleteFn;
    const setClear = setClearFn;
    const setForEach = setForEachFn;
    const setHas = setHasFn;
    const arrayPush = arrayPushFn;
    const hasOwn = objectHasOwnFn;
    const errorCtor = Error;
    const typeErrorCtor = TypeError;
    const rangeErrorCtor = RangeError;
    const stringCtor = String;
    const objectKeys = objectKeysFn;
    const getOwnPropertyDescriptor = getOwnPropertyDescriptorFn;
    const mapSet = mapSetFn;
    const mapGet = mapGetFn;
    const mapDelete = mapDeleteFn;
    const mapClear = mapClearFn;
    const mapForEach = mapForEachFn;
    const asyncDispose = typeof primordials.symbolAsyncDispose === "symbol" ? primordials.symbolAsyncDispose : null;
    const asyncIteratorSym = typeof Symbol.asyncIterator === "symbol" ? Symbol.asyncIterator : null;
    class AmqpError extends errorCtor {
        constructor(code, message) {
            super(message);
            defineProperty(this, "name", { __proto__: null, value: "AmqpError", writable: true, enumerable: false, configurable: true });
            defineProperty(this, "code", { __proto__: null, value: code, writable: true, enumerable: true, configurable: true });
        }
    }
    function errorFromResponse(res) {
        if (res && res.name === "TypeError") return new typeErrorCtor(res.message);
        if (res && res.name === "RangeError") return new rangeErrorCtor(res.message);
        return new AmqpError(res ? res.code : "VAEL_AMQP_IO", res ? res.message : "AMQP operation failed");
    }
    function unwrap(res) {
        if (res && res.ok) return res.value;
        throw errorFromResponse(res);
    }
    function attachDispose(obj, fn) {
        if (asyncDispose !== null) {
            defineProperty(obj, asyncDispose, { __proto__: null, value: fn, enumerable: false, writable: false, configurable: false });
        }
        return freeze(obj);
    }
    // Null-prototype copy of a handle literal (see the Redis facade):
    // no prototype means no `then`, so returning the handle from an
    // `async function` can never consult a poisoned
    // `Object.prototype.then` after native acquisition.
    function nullProtoHandle(obj) {
        const out = objectCreate(null);
        const ks = objectKeys(obj);
        for (let i = 0; i < ks.length; i++) {
            objectDefineProperty(out, ks[i], { __proto__: null, value: obj[ks[i]], enumerable: true, writable: true, configurable: true });
        }
        return out;
    }
    // Species-free indexed settlement (see the Redis facade): all
    // promises in `arr` are already started; `await` never consults
    // `constructor`/`Symbol.species`.
    async function settleAllIndexed(arr) {
        for (let i = 0; i < arr.length; i++) {
            try { await arr[i]; } catch {}
        }
    }
    async function connect(options) {
        const res = await ops.op_vael_amqp_connect(options);
        if (!res || !res.ok) unwrap(res);
        const connRid = res.id;
        // Post-open setup wrapped: any throw during facade
        // construction releases the newly opened native connection.
        try {
        let connClosed = false;
        const openChannels = new setCtor();
        function ensureConnOpen() {
            if (connClosed) throw new AmqpError("VAEL_AMQP_CLOSED", "AMQP connection is closed");
        }
        async function createChannel() {
            ensureConnOpen();
            const chRes = await ops.op_vael_amqp_create_channel(connRid);
            if (!chRes || !chRes.ok) unwrap(chRes);
            const chRid = chRes.id;
            // Connection closed while the native open was in flight:
            // close the fresh channel instead of stranding it untracked.
            if (connClosed) {
                try { await ops.op_vael_amqp_channel_close(chRid); } catch {}
                throw new AmqpError("VAEL_AMQP_CLOSED", "AMQP connection is closed");
            }
            // Setup after native channel creation is wrapped: any
            // failure closes the fresh native channel instead of
            // leaking an untracked handle.
            try {
            let chClosed = false;
            let handlerDepth = 0;
            const consumerLoops = new mapCtor();
            const consumerDones = new mapCtor();
            // Tags whose done promise has settled. Pending entries are
            // never evicted (their callers may still be awaiting them);
            // only settled entries past the 256 cap are FIFO-evicted.
            const consumerDonesSettled = new setCtor();
            function evictConsumerDones() {
                for (;;) {
                    let settledCount = 0;
                    reflectApply(setForEach, consumerDonesSettled, [(t) => {
                        if (reflectApply(mapGet, consumerDones, [t]) !== undefined) settledCount++;
                    }]);
                    if (settledCount <= 256) return;
                    // Find the oldest settled entry in insertion order.
                    let oldest;
                    let found = false;
                    reflectApply(mapForEach, consumerDones, [(_v, k) => {
                        if (!found && reflectApply(setHas, consumerDonesSettled, [k])) {
                            oldest = k;
                            found = true;
                        }
                    }]);
                    if (!found) return;
                    reflectApply(mapDelete, consumerDones, [oldest]);
                    reflectApply(setDelete, consumerDonesSettled, [oldest]);
                }
            }
            // Strict option copy for passing options to Rust (which
            // validates strictly): Proxy rejected first; ALL own keys
            // inspected via captured `reflectOwnKeys` — any symbol key,
            // any non-enumerable own key, or any accessor descriptor
            // throws TypeError (never silently discarded, so e.g. an
            // accessor `exclusive` alongside `onError` fails loudly
            // instead of being dropped). Remaining own enumerable data
            // properties (except `omitKey`) are copied onto
            // `Object.create(null)` via defineProperty, without
            // invoking any getter.
            function copyOptsWithout(source, omitKey) {
                if (typeof ops.op_vael_amqp_is_proxy === "function" && ops.op_vael_amqp_is_proxy(source)) {
                    throw new typeErrorCtor("options must be a plain object");
                }
                // Plain-object prototype check (bootstrap-captured
                // `Object.getPrototypeOf` reads only the receiver's
                // [[Prototype]] slot): custom-prototype option objects
                // are rejected identically to the Rust validation,
                // before anything is copied.
                const proto = objectGetPrototypeOf(source);
                if (proto !== objectProto && proto !== null) throw new typeErrorCtor("options must be a plain object");
                const allKeys = reflectApply(reflectOwnKeys, undefined, [source]);
                const out = objectCreate(null);
                for (let ki = 0; ki < allKeys.length; ki++) {
                    const k = allKeys[ki];
                    if (typeof k !== "string") throw new typeErrorCtor("options keys must be strings");
                    const d = objectGetOwnPropertyDescriptor(source, k);
                    if (!d || d.enumerable !== true) throw new typeErrorCtor("options properties must be enumerable");
                    if (!reflectApply(hasOwn, d, ["value"])) throw new typeErrorCtor("options properties must be data properties");
                    if (k === omitKey) continue;
                    objectDefineProperty(out, k, { __proto__: null, value: d.value, enumerable: true, writable: true, configurable: true });
                }
                return out;
            }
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
            async function confirmSelect() {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_confirm_select(chRid));
            }
            async function publish(exchange, routingKey, content, opts) {
                ensureChOpen();
                unwrap(await ops.op_vael_amqp_publish(chRid, [exchange, routingKey, content, opts]));
            }
            async function takeReturns() {
                ensureChOpen();
                return unwrap(await ops.op_vael_amqp_take_returns(chRid));
            }
            async function get(queue, opts) {
                ensureChOpen();
                return unwrap(await ops.op_vael_amqp_get(chRid, [queue, opts]));
            }
            async function consume(queue, onMessage, opts) {
                ensureChOpen();
                if (typeof onMessage !== "function") throw new typeErrorCtor("onMessage must be a function");
                let onError = null;
                let opOpts = opts;
                if (opts && typeof opts === "object") {
                    if (typeof ops.op_vael_amqp_is_proxy === "function" && ops.op_vael_amqp_is_proxy(opts)) {
                        throw new typeErrorCtor("options must be a plain object");
                    }
                    // onError as own data only: no prototype walk, no getter.
                    const onErrorDesc = getOwnPropertyDescriptor(opts, "onError");
                    if (onErrorDesc) {
                        if (!reflectApply(hasOwn, onErrorDesc, ["value"])) throw new typeErrorCtor("onError must be a data property");
                        if (onErrorDesc.value !== undefined && typeof onErrorDesc.value !== "function") {
                            throw new typeErrorCtor("onError must be a function");
                        }
                        onError = onErrorDesc.value || null;
                        opOpts = copyOptsWithout(opts, "onError");
                    }
                }
                const cRes = await ops.op_vael_amqp_consume(chRid, [queue, opOpts]);
                if (!cRes || !cRes.ok) unwrap(cRes);
                const tag = cRes.consumerTag;
                const cRid = cRes.consumerRid;
                // Channel/connection may have closed while the native
                // consume was in flight: close the fresh consumer instead
                // of leaking an untracked native registration.
                if (chClosed || connClosed) {
                    try { await ops.op_vael_amqp_consumer_close(chRid, cRid); } catch {}
                    throw new AmqpError("VAEL_AMQP_CLOSED", "AMQP channel is closed");
                }
                // Setup after native handle creation is wrapped: any
                // failure closes the fresh native consumer below instead
                // of leaking an untracked registration.
                try {
                let settleResolve;
                let settleReject;
                const donePromise = new promiseCtor((resolve, reject) => {
                    settleResolve = resolve;
                    settleReject = reject;
                });
                // Species-free swallow via async/await (R8).
                (async () => { try { await donePromise; } catch {} })();
                // A reused tag starts pending again, never settled.
                reflectApply(setDelete, consumerDonesSettled, [tag]);
                reflectApply(mapSet, consumerDones, [tag, donePromise]);
                evictConsumerDones();
                const entry = { cRid, tag, done: donePromise, error: null };
                // Register BEFORE starting the pump so teardown paths
                // always observe this entry.
                reflectApply(mapSet, consumerLoops, [tag, entry]);
                const pump = (async () => {
                    let pumpError = null;
                    let hasPumpError = false;
                    try {
                        while (!chClosed && !connClosed) {
                            const nextRes = await ops.op_vael_amqp_consume_next(cRid);
                            if (!nextRes || !nextRes.ok) {
                                pumpError = errorFromResponse(nextRes);
                                hasPumpError = true;
                                break;
                            }
                            if (nextRes.value === null) break;
                            handlerDepth++;
                            try {
                                await onMessage(nextRes.value);
                            } catch (e) {
                                pumpError = e;
                                hasPumpError = true;
                                break;
                            } finally {
                                handlerDepth--;
                            }
                        }
                    } catch (e) {
                        pumpError = e;
                        hasPumpError = true;
                    } finally {
                        // Identity check: never clobber — and never cancel
                        // on the broker — a newer consumer that reused
                        // this tag after we were replaced. Only the
                        // current entry's native consumer is closed;
                        // a stale entry merely RELEASES its own native
                        // resource (bound to its own cRid) with no frame.
                        const isCurrent = reflectApply(mapGet, consumerLoops, [tag]) === entry;
                        if (isCurrent) {
                            reflectApply(mapDelete, consumerLoops, [tag]);
                        }
                        try {
                            if (isCurrent) await ops.op_vael_amqp_consumer_close(chRid, cRid);
                            else await ops.op_vael_amqp_consumer_release(cRid);
                        } catch {}
                        // Mark settled + evict IMMEDIATELY upon settlement,
                        // BEFORE awaiting user onError below, so a stalled
                        // onError can never let settled entries pass the cap.
                        const markSettledNow = () => {
                            if (reflectApply(mapGet, consumerDones, [tag]) === donePromise) {
                                reflectApply(setAdd, consumerDonesSettled, [tag]);
                            }
                            evictConsumerDones();
                        };
                        if (hasPumpError) {
                            entry.error = pumpError;
                            settleReject(pumpError);
                            markSettledNow();
                            if (onError) {
                                try { await onError(pumpError); } catch {}
                            }
                        } else {
                            settleResolve();
                            markSettledNow();
                        }
                    }
                })();
                entry.pump = pump;
                return tag;
                } catch (setupErr) {
                    try { await ops.op_vael_amqp_consumer_close(chRid, cRid); } catch {}
                    throw setupErr;
                }
            }
            async function consumerDone(consumerTag) {
                if (typeof consumerTag !== "string") throw new typeErrorCtor("consumerTag must be a string");
                // Never delete here: cleanup happens only via settled-FIFO
                // eviction or channel close, so two concurrent callers
                // both observe the real outcome.
                return await reflectApply(mapGet, consumerDones, [consumerTag]);
            }
            async function consumeIterator(queue, opts) {
                ensureChOpen();
                const cRes = await ops.op_vael_amqp_consume(chRid, [queue, opts]);
                if (!cRes || !cRes.ok) unwrap(cRes);
                const cRid = cRes.consumerRid;
                const tag = cRes.consumerTag;
                if (chClosed || connClosed) {
                    try { await ops.op_vael_amqp_consumer_close(chRid, cRid); } catch {}
                    throw new AmqpError("VAEL_AMQP_CLOSED", "AMQP channel is closed");
                }
                // Wrapped setup (see consume()): failures close the
                // fresh native consumer instead of leaking it.
                try {
                let finished = false;
                let iterEntry = null;
                async function closeConsumer() {
                    if (finished) return;
                    finished = true;
                    const isCurrent = !!(iterEntry && reflectApply(mapGet, consumerLoops, [tag]) === iterEntry);
                    if (isCurrent) {
                        reflectApply(mapDelete, consumerLoops, [tag]);
                    }
                    try {
                        if (isCurrent) await ops.op_vael_amqp_consumer_close(chRid, cRid);
                        else await ops.op_vael_amqp_consumer_release(cRid);
                    } catch {}
                }
                // Register so cancel(), channel.close(), and conn.close()
                // all tear this consumer down like callback consumers.
                iterEntry = { cRid, tag, done: null, error: null, pump: null, iteratorClose: closeConsumer };
                reflectApply(mapSet, consumerLoops, [tag, iterEntry]);
                // Null-prototype iterator: returned from this `async`
                // function, so it must have no `then` for a poisoned
                // `Object.prototype.then` to intercept.
                const iterator = nullProtoHandle({
                    async next() {
                        if (finished) return nullProtoHandle({ value: undefined, done: true });
                        const nextRes = await ops.op_vael_amqp_consume_next(cRid);
                        if (finished) return nullProtoHandle({ value: undefined, done: true });
                        if (!nextRes || !nextRes.ok) {
                            const err = errorFromResponse(nextRes);
                            await closeConsumer();
                            throw err;
                        }
                        if (nextRes.value === null) {
                            await closeConsumer();
                            return nullProtoHandle({ value: undefined, done: true });
                        }
                        return nullProtoHandle({ value: nextRes.value, done: false });
                    },
                    async return() {
                        await closeConsumer();
                        return nullProtoHandle({ value: undefined, done: true });
                    },
                });
                if (asyncIteratorSym !== null) {
                    defineProperty(iterator, asyncIteratorSym, {
                        __proto__: null,
                        value() { return iterator; },
                        enumerable: false,
                        configurable: true,
                    });
                }
                if (asyncDispose !== null) {
                    defineProperty(iterator, asyncDispose, {
                        __proto__: null,
                        value: async () => { await iterator.return(); },
                        enumerable: false,
                        writable: false,
                        configurable: false,
                    });
                }
                return freeze(iterator);
                } catch (setupErr) {
                    try { await ops.op_vael_amqp_consumer_close(chRid, cRid); } catch {}
                    throw setupErr;
                }
            }
            async function cancel(consumerTag) {
                ensureChOpen();
                if (typeof consumerTag !== "string") throw new typeErrorCtor("consumerTag must be a string");
                const entry = reflectApply(mapGet, consumerLoops, [consumerTag]);
                unwrap(await ops.op_vael_amqp_cancel(chRid, consumerTag));
                // consumerDones entry intentionally retained: it settles
                // via the pump and is cleaned up by settled-FIFO eviction
                // or channel close, so awaiters observe the real outcome.
                if (entry) {
                    if (entry.iteratorClose) {
                        await entry.iteratorClose();
                    } else {
                        await ops.op_vael_amqp_consumer_close(chRid, entry.cRid);
                        // From inside a handler this pump is the caller:
                        // awaiting it would deadlock.
                        if (handlerDepth === 0) await entry.pump;
                    }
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
                const loops = [];
                // EVERYTHING (openChannels mutation, consumer teardown)
                // sits inside try/finally so no throw can ever skip the
                // native channel close in the finally block. Captured
                // primordials via Reflect.apply only (never live .call).
                try {
                    reflectApply(setDelete, openChannels, [closeChannel]);
                    // Snapshot with captured Map primordials only, via
                    // objectDefineProperty own-index writes (never an
                    // inherited Array.prototype numeric setter).
                    let loopIdx = 0;
                    reflectApply(mapForEach, consumerLoops, [(entry) => { objectDefineProperty(loops, stringCtor(loopIdx++), { __proto__: null, value: entry, enumerable: true, writable: true, configurable: true }); }]);
                    reflectApply(mapClear, consumerLoops, []);
                    reflectApply(setClear, consumerDonesSettled, []);
                    reflectApply(mapClear, consumerDones, []);
                    for (let i = 0; i < loops.length; i++) {
                        const entry = loops[i];
                        try {
                            if (entry.iteratorClose) await entry.iteratorClose();
                            else await ops.op_vael_amqp_consumer_close(chRid, entry.cRid);
                        } catch {}
                    }
                } finally {
                    try {
                        await ops.op_vael_amqp_channel_close(chRid);
                    } finally {
                        // Callback-initiated close runs inside a pump handler:
                        // awaiting that pump here would deadlock.
                        if (handlerDepth === 0) {
                            const pumps = [];
                            let pumpIdx = 0;
                            for (let i = 0; i < loops.length; i++) {
                                if (loops[i].pump) objectDefineProperty(pumps, stringCtor(pumpIdx++), { __proto__: null, value: loops[i].pump, enumerable: true, writable: true, configurable: true });
                            }
                            await settleAllIndexed(pumps);
                        }
                    }
                }
            }
            reflectApply(setAdd, openChannels, [closeChannel]);
            return attachDispose(nullProtoHandle({
                declareExchange, deleteExchange, declareQueue, deleteQueue, bindQueue,
                publish, get, consume, consumeIterator, consumerDone, cancel,
                ack, nack, qos, confirmSelect, takeReturns, close: closeChannel,
            }), closeChannel);
            } catch (setupErr) {
                try { await ops.op_vael_amqp_channel_close(chRid); } catch {}
                throw setupErr;
            }
        }
        async function close() {
            if (connClosed) return;
            connClosed = true;
            try {
                const chs = [];
                let chIdx = 0;
                reflectApply(setForEach, openChannels, [(fn) => { objectDefineProperty(chs, stringCtor(chIdx++), { __proto__: null, value: fn, enumerable: true, writable: true, configurable: true }); }]);
                reflectApply(setClear, openChannels, []);
                const calls = [];
                let callIdx = 0;
                for (let i = 0; i < chs.length; i++) {
                    let p;
                    try { p = chs[i](); } catch (invokeErr) { p = new promiseCtor((resolve, reject) => reject(invokeErr)); }
                    objectDefineProperty(calls, stringCtor(callIdx++), { __proto__: null, value: p, enumerable: true, writable: true, configurable: true });
                }
                await settleAllIndexed(calls);
            } finally {
                await ops.op_vael_amqp_conn_close(connRid);
            }
        }
        return attachDispose(nullProtoHandle({ createChannel, close }), close);
        } catch (setupErr) {
            try { await ops.op_vael_amqp_conn_close(connRid); } catch {}
            throw setupErr;
        }
    }
    return freeze({ AmqpError, connect });
})();"#;
