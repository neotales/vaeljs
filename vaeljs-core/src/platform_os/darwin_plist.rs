//! V8 ops for the portable `vael:darwin/plist` codec (split from
//! `darwin.rs` so embedders can enable only the pure-Rust plist codec
//! via the `vael-darwin-plist` feature without native Darwin bindings;
//! see DARWIN-19).

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::darwin::DarwinErrorCode;
use vaeljs_std::darwin::plist::{
    self, MAX_PLIST_BYTES, MAX_PLIST_DEPTH, MAX_PLIST_OBJECTS, PlistError, PlistIoError, PlistValue,
};

use super::{
    BindingError, JsInput, JsOutcome, MAX_SAFE_INTEGER_F64, MAX_STRING_ARG_BYTES, ParseV8Input,
    PlatformOsState, ToV8Payload, bytes_to_v8, null_obj, own_descriptor_bool, own_descriptor_field,
    parse_options_v8_with_key_limit, read_str_with_code, read_uint8_array_with_code, run_blocking,
    set_prop_checked, shield_then,
};

const APPLE_EPOCH_UNIX_OFFSET_SECS: f64 = 978_307_200.0;

/// Converts Apple-epoch seconds to JS Date epoch milliseconds using
/// INTEGER arithmetic with millisecond ROUNDING: split the `f64`
/// into whole seconds, round the fractional part to whole
/// milliseconds (`(frac * 1000.0).round()`), then
/// `(whole_secs + epoch_offset) * 1000 + ms_frac`, all in `i64`.
/// Computing `(apple_secs + offset) * 1000.0` in `f64` loses up to
/// 1ms to cancellation/rounding for sub-second dates at large
/// magnitudes, and truncating a nanosecond count
/// (`nanos / 1_000_000`) loses 1ms whenever the `f64` fraction sits
/// just below an exact millisecond (e.g. `2026-01-02T03:04:05.002Z`
/// at 2^29 seconds). Rounding the millisecond fraction is exact
/// for every value in the supported plist date range and correct
/// for negative pre-epoch dates too (floor split keeps the fraction
/// in `[0, 1)`). Returns `None` for non-finite or out-of-`i64`
/// inputs.
fn apple_secs_to_js_ms(apple_secs: f64) -> Option<f64> {
    if !apple_secs.is_finite() {
        return None;
    }
    let whole = apple_secs.floor();
    if whole < i64::MIN as f64 || whole >= i64::MAX as f64 {
        return None;
    }
    let mut whole_i64 = whole as i64;
    let mut ms_frac = ((apple_secs - whole) * 1000.0).round() as i64;
    if ms_frac >= 1000 {
        whole_i64 = whole_i64.checked_add(1)?;
        ms_frac = 0;
    }
    let ms = whole_i64
        .checked_add(APPLE_EPOCH_UNIX_OFFSET_SECS as i64)?
        .checked_mul(1000)?
        .checked_add(ms_frac)?;
    Some(ms as f64)
}

/// Converts a JS Date millisecond value to Apple-epoch seconds by
/// integer-splitting the (integral, JS-range) millisecond count:
/// `(whole_unix_secs - apple_epoch_offset) + ms_rem / 1000`.
/// Returns `None` outside the exact `i64` millisecond range.
fn js_ms_to_apple_secs(ms: f64) -> Option<f64> {
    if !ms.is_finite() {
        return None;
    }
    // Valid JS Date values are integral milliseconds within
    // ±8.64e15; round defensively, then range-check the cast.
    let rounded = ms.round();
    if rounded < i64::MIN as f64 || rounded > i64::MAX as f64 {
        return None;
    }
    let ms_i = rounded as i64;
    let whole_unix_secs = ms_i.div_euclid(1000);
    let rem_ms = ms_i.rem_euclid(1000);
    let apple_whole = whole_unix_secs.checked_sub(APPLE_EPOCH_UNIX_OFFSET_SECS as i64)?;
    Some(apple_whole as f64 + rem_ms as f64 / 1000.0)
}

fn map_plist_err(err: PlistError) -> BindingError {
    let code = match err {
        PlistError::LimitExceeded(_) => DarwinErrorCode::LimitExceeded.as_str(),
        PlistError::CyclicReference | PlistError::InvalidFormat(_) => {
            DarwinErrorCode::InvalidFormat.as_str()
        }
    };
    BindingError::coded(code, err.to_string())
}

fn map_plist_io_err(err: PlistIoError) -> BindingError {
    match err {
        PlistIoError::Plist(pe) => map_plist_err(pe),
        PlistIoError::Io(io_err) => {
            use std::io::ErrorKind;
            let code = match io_err.kind() {
                ErrorKind::NotFound => DarwinErrorCode::NotFound.as_str(),
                ErrorKind::PermissionDenied => DarwinErrorCode::PermissionDenied.as_str(),
                ErrorKind::InvalidInput | ErrorKind::IsADirectory => {
                    DarwinErrorCode::InvalidInput.as_str()
                }
                _ => DarwinErrorCode::System.as_str(),
            };
            BindingError::coded(code, format!("plist file I/O failed: {io_err}"))
        }
    }
}

enum PlistInputArg {
    Xml(String),
    Bytes(Vec<u8>),
}

impl ParseV8Input for PlistInputArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_string() {
            read_str_with_code(
                scope,
                val,
                "input must be a string or Uint8Array",
                MAX_PLIST_BYTES,
                DarwinErrorCode::LimitExceeded.as_str(),
                DarwinErrorCode::InvalidFormat.as_str(),
            )
            .map(Self::Xml)
        } else if val.is_uint8_array() {
            read_uint8_array_with_code(
                scope,
                val,
                "input must be a string or Uint8Array",
                MAX_PLIST_BYTES,
                DarwinErrorCode::LimitExceeded.as_str(),
            )
            .map(Self::Bytes)
        } else {
            Err(BindingError::Type("input must be a string or Uint8Array"))
        }
    }
}

struct PlistXmlArg(String);
impl ParseV8Input for PlistXmlArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_str_with_code(
            scope,
            val,
            "xml must be a string",
            MAX_PLIST_BYTES,
            DarwinErrorCode::LimitExceeded.as_str(),
            DarwinErrorCode::InvalidFormat.as_str(),
        )
        .map(Self)
    }
}

struct PlistBytesArg(Vec<u8>);
impl ParseV8Input for PlistBytesArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_uint8_array_with_code(
            scope,
            val,
            "bytes must be a Uint8Array",
            MAX_PLIST_BYTES,
            DarwinErrorCode::LimitExceeded.as_str(),
        )
        .map(Self)
    }
}

struct PlistPathArg(String);
impl ParseV8Input for PlistPathArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        // Matching Lite's `read_plist_path`: unpaired surrogates
        // carry `VAEL_DARWIN_INVALID_FORMAT` on plist paths.
        let s = read_str_with_code(
            scope,
            val,
            "path must be a string",
            MAX_STRING_ARG_BYTES,
            DarwinErrorCode::LimitExceeded.as_str(),
            DarwinErrorCode::InvalidFormat.as_str(),
        )?;
        if s.contains('\0') {
            return Err(BindingError::Type("path must not contain NUL bytes"));
        }
        Ok(Self(s))
    }
}

struct PlistValueArg(PlistValue);
impl ParseV8Input for PlistValueArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut objects = 0usize;
        let budget = std::cell::Cell::new(0usize);
        v8_to_plist_value(scope, val, 0, &mut objects, &budget).map(Self)
    }
}

fn charge_plist_bytes(
    bytes: &std::cell::Cell<usize>,
    additional: usize,
) -> Result<(), BindingError> {
    bytes.set(bytes.get().saturating_add(additional));
    if bytes.get() > MAX_PLIST_BYTES {
        return Err(BindingError::coded(
            DarwinErrorCode::LimitExceeded.as_str(),
            "plist cumulative decoded bytes exceed MAX_PLIST_BYTES",
        ));
    }
    Ok(())
}

fn v8_to_plist_value<'s>(
    scope: &v8::PinScope<'s, '_>,
    val: v8::Local<'s, v8::Value>,
    depth: usize,
    objects: &mut usize,
    budget: &std::cell::Cell<usize>,
) -> Result<PlistValue, BindingError> {
    if depth >= MAX_PLIST_DEPTH {
        return Err(BindingError::coded(
            DarwinErrorCode::LimitExceeded.as_str(),
            "plist nesting exceeds MAX_PLIST_DEPTH",
        ));
    }
    *objects = objects.saturating_add(1);
    if *objects > MAX_PLIST_OBJECTS {
        return Err(BindingError::coded(
            DarwinErrorCode::LimitExceeded.as_str(),
            "plist object count exceeds MAX_PLIST_OBJECTS",
        ));
    }
    // Per-object overhead is charged against the cumulative budget
    // too, so container entry storage cannot amplify past the cap.
    charge_plist_bytes(budget, std::mem::size_of::<PlistValue>())?;

    if val.is_string() {
        let s = read_str_with_code(
            scope,
            val,
            "plist string must be a string",
            MAX_PLIST_BYTES,
            DarwinErrorCode::LimitExceeded.as_str(),
            DarwinErrorCode::InvalidFormat.as_str(),
        )?;
        // Cumulative budget (DARWIN-01): shared references must not
        // amplify JS heap into unbounded Rust allocations.
        charge_plist_bytes(budget, s.len())?;
        return Ok(PlistValue::String(s));
    }
    if val.is_boolean() {
        return Ok(PlistValue::Boolean(val.boolean_value(scope)));
    }
    if val.is_number() {
        let Some(num) = val.number_value(scope) else {
            return Err(BindingError::Type("invalid number in plist value"));
        };
        if !num.is_finite() {
            return Err(BindingError::coded(
                DarwinErrorCode::InvalidFormat.as_str(),
                "plist number must be finite",
            ));
        }
        if num.fract() == 0.0
            && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&num)
            && !(num == 0.0 && num.is_sign_negative())
        {
            return Ok(PlistValue::Integer(num as i64));
        }
        return Ok(PlistValue::Real(num));
    }
    if val.is_date() {
        let Ok(d) = v8::Local::<v8::Date>::try_from(val) else {
            return Err(BindingError::Type("invalid Date in plist value"));
        };
        let ms = d.value_of();
        if !ms.is_finite() {
            return Err(BindingError::Type("invalid Date in plist value"));
        }
        // Integer-split the integral millisecond value so the
        // conversion does not drift through `(ms / 1000.0) - offset`
        // in f64 (which smeared `.002` into `.002000093` at large
        // magnitudes); the XML formatter rounds back to exact
        // milliseconds.
        let apple_secs =
            js_ms_to_apple_secs(ms).ok_or(BindingError::Type("invalid Date in plist value"))?;
        return Ok(PlistValue::Date(apple_secs));
    }
    if val.is_uint8_array() {
        let bytes = read_uint8_array_with_code(
            scope,
            val,
            "plist binary data must be a Uint8Array",
            MAX_PLIST_BYTES,
            DarwinErrorCode::LimitExceeded.as_str(),
        )?;
        charge_plist_bytes(budget, bytes.len())?;
        return Ok(PlistValue::Data(bytes));
    }
    if val.is_array() {
        if val.is_proxy() {
            return Err(BindingError::Type("plist array must not be a Proxy"));
        }
        let arr = v8::Local::<v8::Array>::try_from(val)
            .map_err(|_| BindingError::Type("invalid array in plist value"))?;
        let len = arr.length() as usize;
        if len > MAX_PLIST_OBJECTS {
            return Err(BindingError::coded(
                DarwinErrorCode::LimitExceeded.as_str(),
                "plist array exceeds MAX_PLIST_OBJECTS",
            ));
        }
        // Reject ANY extra own properties beyond indices
        // `0..len`, `"length"`, and the exact anti-thenable shield
        // (`shield_then_obj`/`shield_then`): an own NON-ENUMERABLE,
        // NON-ACCESSOR `then` data property whose value is
        // `undefined` (decoded plist arrays carry one — without
        // this allowance `stringifyXml(parseXml(...))` broke on
        // every array). ANY enumerable non-index property, ANY
        // accessor on `then`, ANY non-`undefined` `then`, and ANY
        // other own string/symbol property is rejected BEFORE
        // reading elements: a named enumerable getter (`a.evil`)
        // must never run (`ran === 0`) and never be silently
        // dropped. `get_own_property_names` with `ALL_PROPERTIES`
        // lists names/descriptors only — it does not invoke
        // getters. A valid array has at most `len + 2` own
        // properties (indices present + `length` + shield `then`).
        // ZERO-ALLOC key-length gate: `utf8_length` reads V8's
        // cached length with NO Rust heap allocation — a valid
        // `u32` array index is at most 10 ASCII bytes
        // (`"4294967295"`), `"length"` is 6, `"then"` is 4 — so a
        // key longer than 10 bytes is rejected IMMEDIATELY,
        // before any conversion to a Rust `String`.
        {
            let Ok(arr_obj) = v8::Local::<v8::Object>::try_from(val) else {
                return Err(BindingError::Type("invalid array in plist value"));
            };
            let args = v8::GetPropertyNamesArgs {
                mode: v8::KeyCollectionMode::OwnOnly,
                property_filter: v8::PropertyFilter::ALL_PROPERTIES,
                index_filter: v8::IndexFilter::IncludeIndices,
                key_conversion: v8::KeyConversionMode::ConvertToString,
            };
            let Some(names) = arr_obj.get_own_property_names(scope, args) else {
                return Err(BindingError::Type("invalid array in plist value"));
            };
            if names.length() as usize > len.saturating_add(2) {
                return Err(BindingError::Type(
                    "plist array must not contain extra properties",
                ));
            }
            for i in 0..names.length() {
                let Some(name_val) = names.get_index(scope, i) else {
                    return Err(BindingError::Type("invalid array in plist value"));
                };
                if name_val.is_symbol() || !name_val.is_string() {
                    return Err(BindingError::Type(
                        "plist array must not contain extra properties",
                    ));
                }
                let Ok(key_str) = v8::Local::<v8::String>::try_from(name_val) else {
                    return Err(BindingError::Type(
                        "plist array must not contain extra properties",
                    ));
                };
                if key_str.utf8_length(scope) > 10 {
                    return Err(BindingError::Type(
                        "plist array must not contain extra properties",
                    ));
                }
                let name = key_str.to_rust_string_lossy(scope);
                if name == "length" {
                    continue;
                }
                if name == "then" {
                    // Allow ONLY the exact shield shape: own
                    // non-enumerable, non-accessor data property
                    // with value `undefined`. Reading its
                    // descriptor never invokes a getter.
                    let then_key: v8::Local<'_, v8::Name> = key_str.into();
                    let Some(desc_val) = arr_obj.get_own_property_descriptor(scope, then_key)
                    else {
                        return Err(BindingError::Type(
                            "plist array must not contain extra properties",
                        ));
                    };
                    let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
                        return Err(BindingError::Type(
                            "plist array must not contain extra properties",
                        ));
                    };
                    let is_accessor = own_descriptor_field(scope, desc, "get")?.is_some()
                        || own_descriptor_field(scope, desc, "set")?.is_some();
                    let is_enumerable = own_descriptor_bool(scope, desc, "enumerable")?;
                    let then_value = own_descriptor_field(scope, desc, "value")?;
                    if is_accessor || is_enumerable || !then_value.is_some_and(|v| v.is_undefined())
                    {
                        return Err(BindingError::Type(
                            "plist array must not contain extra properties",
                        ));
                    }
                    continue;
                }
                let valid_index = name
                    .parse::<usize>()
                    .is_ok_and(|idx| idx < len && idx.to_string() == name);
                if !valid_index {
                    return Err(BindingError::Type(
                        "plist array must not contain extra properties",
                    ));
                }
            }
        }
        // Charge container entry overhead BEFORE pushing elements.
        charge_plist_bytes(
            budget,
            len.saturating_mul(std::mem::size_of::<PlistValue>()),
        )?;
        let mut items = Vec::with_capacity(len);
        for idx in 0..arr.length() {
            let Some(key) = v8::Integer::new_from_unsigned(scope, idx).to_string(scope) else {
                return Err(BindingError::Type("invalid array index in plist"));
            };
            let key_name: v8::Local<'_, v8::Name> = key.into();
            if !arr.has_own_property(scope, key_name).unwrap_or(false) {
                return Err(BindingError::Type("plist arrays must not be sparse"));
            }
            let Some(desc_val) = arr.get_own_property_descriptor(scope, key_name) else {
                return Err(BindingError::Type("invalid array element in plist"));
            };
            let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
                return Err(BindingError::Type("invalid array descriptor in plist"));
            };
            if own_descriptor_field(scope, desc, "get")?.is_some()
                || own_descriptor_field(scope, desc, "set")?.is_some()
            {
                return Err(BindingError::Type(
                    "plist array must not contain accessor properties",
                ));
            }
            let elem = own_descriptor_field(scope, desc, "value")?
                .unwrap_or_else(|| v8::undefined(scope).into());
            items.push(v8_to_plist_value(scope, elem, depth + 1, objects, budget)?);
        }
        return Ok(PlistValue::Array(items));
    }
    if val.is_object() {
        if val.is_proxy()
            || val.is_function()
            || val.is_reg_exp()
            || val.is_map()
            || val.is_set()
            || val.is_array_buffer()
            || val.is_array_buffer_view()
            || val.is_native_error()
            || val.is_boolean_object()
            || val.is_number_object()
            || val.is_string_object()
            || val.is_symbol_object()
            || val.is_big_int_object()
            || val.is_promise()
            || val.is_weak_map()
            || val.is_weak_set()
        {
            return Err(BindingError::Type("unsupported object type in plist value"));
        }
        let mut dict = BTreeMap::new();
        // Keys are length-checked against the LIVE remaining budget
        // (recomputed from the budget cell on every iteration,
        // never snapshotted at dictionary entry) BEFORE conversion.
        parse_options_v8_with_key_limit(
            scope,
            val,
            false,
            "plist value contains an unsupported type",
            || MAX_PLIST_BYTES.saturating_sub(budget.get()),
            DarwinErrorCode::LimitExceeded.as_str(),
            |scope, k, v| {
                // Charge the key bytes AND container entry overhead
                // against the budget BEFORE recursively converting
                // the value (and before pushing into the map).
                charge_plist_bytes(
                    budget,
                    k.len().saturating_add(std::mem::size_of::<PlistValue>()),
                )?;
                let converted = v8_to_plist_value(scope, v, depth + 1, objects, budget)?;
                dict.insert(k.to_owned(), converted);
                Ok(())
            },
        )?;
        return Ok(PlistValue::Dict(dict));
    }

    Err(BindingError::Type("unsupported JavaScript value in plist"))
}

fn plist_value_to_v8<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    val: PlistValue,
) -> Result<v8::Local<'a, v8::Value>, BindingError> {
    match val {
        PlistValue::String(s) => v8::String::new(scope, &s).map(Into::into).ok_or_else(|| {
            BindingError::coded(
                DarwinErrorCode::System.as_str(),
                "failed to allocate plist string",
            )
        }),
        PlistValue::Integer(i) => {
            // Reject rather than silently round beyond 2^53-1 (DARWIN-21).
            if i.unsigned_abs() > 9_007_199_254_740_991 {
                return Err(BindingError::coded(
                    DarwinErrorCode::InvalidFormat.as_str(),
                    "plist integer exceeds Number.MAX_SAFE_INTEGER",
                ));
            }
            Ok(v8::Number::new(scope, i as f64).into())
        }
        PlistValue::Real(r) => Ok(v8::Number::new(scope, r).into()),
        PlistValue::Boolean(b) => Ok(v8::Boolean::new(scope, b).into()),
        PlistValue::Data(bytes) => bytes_to_v8(scope, bytes),
        PlistValue::Date(apple_secs) => {
            let ms_opt = apple_secs_to_js_ms(apple_secs);
            let ms = ms_opt.unwrap_or(f64::NAN);
            if !ms.is_finite() || ms.abs() > 8.64e15 {
                return Err(BindingError::coded(
                    DarwinErrorCode::InvalidFormat.as_str(),
                    "plist date is out of JavaScript Date range",
                ));
            }
            let date_val: v8::Local<'_, v8::Value> =
                v8::Date::new(scope, ms).map(Into::into).ok_or_else(|| {
                    BindingError::coded(
                        DarwinErrorCode::InvalidFormat.as_str(),
                        "plist date is out of JavaScript Date range",
                    )
                })?;
            // Shield against inherited `Object.prototype.then` /
            // `Date.prototype.then` assimilation at Promise
            // resolution: own non-enumerable `then: undefined`.
            shield_then(scope, date_val);
            Ok(date_val)
        }
        PlistValue::Array(items) => {
            let mut elems = Vec::with_capacity(items.len());
            for item in items {
                elems.push(plist_value_to_v8(scope, item)?);
            }
            let arr = v8::Array::new_with_elements(scope, &elems);
            shield_then(scope, arr.into());
            Ok(arr.into())
        }
        PlistValue::Dict(map) => {
            // Null-prototype dicts can never assimilate an inherited
            // `Object.prototype.then` during Promise resolution.
            let obj = null_obj(scope);
            for (k, v) in map {
                let val_v8 = plist_value_to_v8(scope, v)?;
                set_prop_checked(scope, obj, &k, val_v8)?;
            }
            Ok(obj.into())
        }
    }
}

struct BytesPayload(Vec<u8>);
impl ToV8Payload for BytesPayload {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        bytes_to_v8(scope, self.0)
    }
}

impl ToV8Payload for PlistValue {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        plist_value_to_v8(scope, self)
    }
}

// ---------- vael:darwin/plist ----------

#[op2(fast)]
fn op_vael_darwin_plist_is_available() -> bool {
    true
}

#[op2]
fn op_vael_darwin_plist_parse(#[scoped] input: JsInput<PlistInputArg>) -> JsOutcome<PlistValue> {
    match input.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(PlistInputArg::Xml(xml)) => {
            JsOutcome(plist::parse_plist(xml.as_bytes()).map_err(map_plist_err))
        }
        Ok(PlistInputArg::Bytes(bytes)) => {
            JsOutcome(plist::parse_plist(&bytes).map_err(map_plist_err))
        }
    }
}

#[op2]
fn op_vael_darwin_plist_parse_xml(#[scoped] xml: JsInput<PlistXmlArg>) -> JsOutcome<PlistValue> {
    match xml.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(PlistXmlArg(s)) => JsOutcome(plist::parse_xml_plist(&s).map_err(map_plist_err)),
    }
}

#[op2]
fn op_vael_darwin_plist_parse_binary(
    #[scoped] bytes: JsInput<PlistBytesArg>,
) -> JsOutcome<PlistValue> {
    match bytes.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(PlistBytesArg(b)) => JsOutcome(plist::parse_binary_plist(&b).map_err(map_plist_err)),
    }
}

#[op2]
fn op_vael_darwin_plist_stringify_xml(
    #[scoped] value: JsInput<PlistValueArg>,
) -> JsOutcome<String> {
    match value.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(PlistValueArg(v)) => JsOutcome(plist::to_xml(&v).map_err(map_plist_err)),
    }
}

#[op2]
fn op_vael_darwin_plist_encode_binary(
    #[scoped] value: JsInput<PlistValueArg>,
) -> JsOutcome<BytesPayload> {
    match value.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(PlistValueArg(v)) => JsOutcome(
            plist::to_binary(&v)
                .map(BytesPayload)
                .map_err(map_plist_err),
        ),
    }
}

#[op2]
fn op_vael_darwin_plist_read_file_sync(
    #[scoped] path: JsInput<PlistPathArg>,
) -> JsOutcome<PlistValue> {
    match path.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(PlistPathArg(p)) => {
            JsOutcome(plist::read_file(&PathBuf::from(p)).map_err(map_plist_io_err))
        }
    }
}

#[op2]
async fn op_vael_darwin_plist_read_file(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: JsInput<PlistPathArg>,
) -> JsOutcome<PlistValue> {
    match path.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(PlistPathArg(p)) => {
            let pb = PathBuf::from(p);
            run_blocking(state, DarwinErrorCode::System.as_str(), move || {
                plist::read_file(&pb).map_err(map_plist_io_err)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_darwin_plist_write_xml_file_sync(
    #[scoped] path: JsInput<PlistPathArg>,
    #[scoped] value: JsInput<PlistValueArg>,
) -> JsOutcome<()> {
    let p = match path.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistPathArg(p)) => p,
    };
    let v = match value.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistValueArg(v)) => v,
    };
    JsOutcome(plist::write_xml_file(&PathBuf::from(p), &v).map_err(map_plist_io_err))
}

#[op2]
async fn op_vael_darwin_plist_write_xml_file(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: JsInput<PlistPathArg>,
    #[scoped] value: JsInput<PlistValueArg>,
) -> JsOutcome<()> {
    let p = match path.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistPathArg(p)) => p,
    };
    let v = match value.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistValueArg(v)) => v,
    };
    let pb = PathBuf::from(p);
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        plist::write_xml_file(&pb, &v).map_err(map_plist_io_err)
    })
    .await
}

#[op2]
fn op_vael_darwin_plist_write_binary_file_sync(
    #[scoped] path: JsInput<PlistPathArg>,
    #[scoped] value: JsInput<PlistValueArg>,
) -> JsOutcome<()> {
    let p = match path.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistPathArg(p)) => p,
    };
    let v = match value.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistValueArg(v)) => v,
    };
    JsOutcome(plist::write_binary_file(&PathBuf::from(p), &v).map_err(map_plist_io_err))
}

#[op2]
async fn op_vael_darwin_plist_write_binary_file(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: JsInput<PlistPathArg>,
    #[scoped] value: JsInput<PlistValueArg>,
) -> JsOutcome<()> {
    let p = match path.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistPathArg(p)) => p,
    };
    let v = match value.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistValueArg(v)) => v,
    };
    let pb = PathBuf::from(p);
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        plist::write_binary_file(&pb, &v).map_err(map_plist_io_err)
    })
    .await
}

deno_core::extension!(
    vaeljs_darwin_plist,
    ops = [
        op_vael_darwin_plist_is_available,
        op_vael_darwin_plist_parse,
        op_vael_darwin_plist_parse_xml,
        op_vael_darwin_plist_parse_binary,
        op_vael_darwin_plist_stringify_xml,
        op_vael_darwin_plist_encode_binary,
        op_vael_darwin_plist_read_file_sync,
        op_vael_darwin_plist_read_file,
        op_vael_darwin_plist_write_xml_file_sync,
        op_vael_darwin_plist_write_xml_file,
        op_vael_darwin_plist_write_binary_file_sync,
        op_vael_darwin_plist_write_binary_file,
    ],
    state = |state| {
        state.put(PlatformOsState::capture());
    },
    docs = "Pure-Rust plist codec ops behind `vael:darwin/plist`."
);

#[cfg(test)]
mod apple_date_ms_tests {
    use super::apple_secs_to_js_ms;
    use vaeljs_std::darwin::plist::{PlistValue, parse_xml_plist};

    fn xml_date_ms(text: &str) -> f64 {
        let xml = format!("<plist version=\"1.0\"><date>{text}</date></plist>");
        let PlistValue::Date(secs) = parse_xml_plist(&xml).expect("date plist must parse") else {
            panic!("root must be a date");
        };
        apple_secs_to_js_ms(secs).expect("apple secs must convert")
    }

    #[test]
    fn exact_millisecond_rounding_post_epoch() {
        // Non-dyadic .002 at 2^29-second magnitude must not lose 1 ms.
        assert_eq!(xml_date_ms("2026-01-02T03:04:05.002Z"), 1_767_323_045_002.0);
        assert_eq!(
            apple_secs_to_js_ms(789_015_845.002),
            Some(1_767_323_045_002.0)
        );
    }

    #[test]
    fn exact_millisecond_rounding_pre_epoch() {
        assert_eq!(xml_date_ms("1999-12-31T23:59:59.998Z"), 946_684_799_998.0);
        assert_eq!(
            apple_secs_to_js_ms(-31_622_400.002),
            Some(946_684_799_998.0)
        );
    }
}
