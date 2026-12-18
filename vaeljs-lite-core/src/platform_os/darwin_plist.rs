//! Pure-Rust bounded `vael:darwin/plist` binding for QuickJS (`vaeljs-lite-core`).
//!
//! Strictly `#![forbid(unsafe_code)]`, zero Tokio, zero `libc`: XML and
//! binary `bplist00` parsing/encoding work identically on all OSes,
//! `virtual-fs`, and `wasm32`. Filesystem helpers (`readFile*`, `write*File*`)
//! reject/throw `"VAEL_UNSUPPORTED_PLATFORM"` on `wasm32` and in `virtual-fs`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, TypedArray, Value,
    function::{Rest, This},
    module::ModuleDef,
    object::Property,
};
use vaeljs_std::darwin::plist::{
    self, MAX_PLIST_BYTES, MAX_PLIST_DEPTH, MAX_PLIST_OBJECTS, PlistError, PlistValue,
};

use super::{
    MAX_SAFE_INTEGER_F64, MAX_STRING_ARG_BYTES, define_method, freeze_obj, new_null_obj,
    read_strict_str_with_invalid_code, shield_then_obj, shield_then_value,
};
use crate::native::{
    catch_to_rejected_promise, count_own_properties, is_date, is_own_non_enumerable_then_undefined,
    is_plain_object_class, is_uint8_array, own_array_element, parse_options_with_key_limit,
    throw_coded_error, with_uint8_array_bytes_non_shared,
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

pub(crate) const PLIST_SPECIFIER: &str = "vael:darwin/plist";
pub(crate) const PLIST_EXPORTS: &[&str] = &[
    "isAvailable",
    "parse",
    "parseXml",
    "parseBinary",
    "stringifyXml",
    "encodeBinary",
    "readFile",
    "readFileSync",
    "writeXmlFile",
    "writeXmlFileSync",
    "writeBinaryFile",
    "writeBinaryFileSync",
];

fn map_plist_err_parts(err: &PlistError) -> (&'static str, String) {
    let code = match err {
        PlistError::LimitExceeded(_) => "VAEL_DARWIN_LIMIT_EXCEEDED",
        PlistError::CyclicReference | PlistError::InvalidFormat(_) => "VAEL_DARWIN_INVALID_FORMAT",
    };
    (code, err.to_string())
}

fn throw_plist_err(ctx: &Ctx<'_>, err: &PlistError) -> rquickjs::Error {
    let (code, msg) = map_plist_err_parts(err);
    throw_coded_error(ctx, None, code, &msg)
}

#[cfg(not(target_arch = "wasm32"))]
struct PlistIoErrWrapper(vaeljs_std::darwin::plist::PlistIoError);

#[cfg(not(target_arch = "wasm32"))]
impl super::IntoCodedError for PlistIoErrWrapper {
    fn error_code(&self) -> &'static str {
        match &self.0 {
            vaeljs_std::darwin::plist::PlistIoError::Plist(pe) => map_plist_err_parts(pe).0,
            vaeljs_std::darwin::plist::PlistIoError::Io(io_err) => {
                use std::io::ErrorKind;
                match io_err.kind() {
                    ErrorKind::NotFound => "VAEL_DARWIN_NOT_FOUND",
                    ErrorKind::PermissionDenied => "VAEL_DARWIN_PERMISSION_DENIED",
                    ErrorKind::InvalidInput | ErrorKind::IsADirectory => {
                        "VAEL_DARWIN_INVALID_INPUT"
                    }
                    _ => "VAEL_DARWIN_SYSTEM",
                }
            }
        }
    }

    fn error_message(&self) -> String {
        self.0.to_string()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn throw_plist_io_err(
    ctx: &Ctx<'_>,
    err: vaeljs_std::darwin::plist::PlistIoError,
) -> rquickjs::Error {
    use super::IntoCodedError as _;
    let w = PlistIoErrWrapper(err);
    throw_coded_error(ctx, None, w.error_code(), &w.error_message())
}

fn plist_fs_allowed(ctx: &Ctx<'_>) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        false
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        ctx.userdata::<crate::vael::VaelState>()
            .is_some_and(|s| !s.in_virtual_fs)
    }
}

fn read_date_millis<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<f64> {
    let get_time = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .plist_date_get_time
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    let ms_val: Value<'_> = get_time.call((This(value.clone()),))?;
    ms_val
        .as_number()
        .ok_or_else(|| Exception::throw_type(ctx, "invalid Date in plist value"))
}

fn new_js_date<'js>(ctx: &Ctx<'js>, ms: f64) -> Result<Value<'js>> {
    let date_ctor = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .plist_date_ctor
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    date_ctor.call((ms,))
}

fn charge_plist_bytes<'js>(
    ctx: &Ctx<'js>,
    budget: &std::cell::Cell<usize>,
    additional: usize,
) -> Result<()> {
    budget.set(budget.get().saturating_add(additional));
    if budget.get() > MAX_PLIST_BYTES {
        return Err(throw_coded_error(
            ctx,
            None,
            "VAEL_DARWIN_LIMIT_EXCEEDED",
            "plist cumulative decoded bytes exceed MAX_PLIST_BYTES",
        ));
    }
    Ok(())
}

fn js_to_plist_value<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    depth: usize,
    objects: &mut usize,
    budget: &std::cell::Cell<usize>,
) -> Result<PlistValue> {
    if depth >= MAX_PLIST_DEPTH {
        return Err(throw_coded_error(
            ctx,
            None,
            "VAEL_DARWIN_LIMIT_EXCEEDED",
            "plist nesting exceeds MAX_PLIST_DEPTH",
        ));
    }
    *objects = objects.saturating_add(1);
    if *objects > MAX_PLIST_OBJECTS {
        return Err(throw_coded_error(
            ctx,
            None,
            "VAEL_DARWIN_LIMIT_EXCEEDED",
            "plist object count exceeds MAX_PLIST_OBJECTS",
        ));
    }
    // Per-object overhead charged too, so container entry storage
    // cannot amplify past the cumulative cap.
    charge_plist_bytes(ctx, budget, std::mem::size_of::<PlistValue>())?;

    if val.is_string() {
        let s = read_strict_str_with_invalid_code(
            ctx,
            val,
            "plist string must be a string",
            MAX_PLIST_BYTES,
            "VAEL_DARWIN_LIMIT_EXCEEDED",
            "VAEL_DARWIN_INVALID_FORMAT",
        )?;
        charge_plist_bytes(ctx, budget, s.len())?;
        return Ok(PlistValue::String(s));
    }
    if let Some(b) = val.as_bool() {
        return Ok(PlistValue::Boolean(b));
    }
    if let Some(num) = val.as_number() {
        if !num.is_finite() {
            return Err(throw_coded_error(
                ctx,
                None,
                "VAEL_DARWIN_INVALID_FORMAT",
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
    if is_date(val) {
        let ms = read_date_millis(ctx, val)?;
        if !ms.is_finite() {
            return Err(Exception::throw_type(ctx, "invalid Date in plist value"));
        }
        // Integer-split conversion (see `js_ms_to_apple_secs`) so
        // exact milliseconds do not drift through f64 division.
        let apple_secs = js_ms_to_apple_secs(ms)
            .ok_or_else(|| Exception::throw_type(ctx, "invalid Date in plist value"))?;
        return Ok(PlistValue::Date(apple_secs));
    }
    if is_uint8_array(val) {
        let bytes = with_uint8_array_bytes_non_shared(
            ctx,
            val,
            "plist binary data must be a Uint8Array",
            |bytes| {
                if bytes.len() > MAX_PLIST_BYTES {
                    return Err(throw_coded_error(
                        ctx,
                        None,
                        "VAEL_DARWIN_LIMIT_EXCEEDED",
                        "plist Data exceeds MAX_PLIST_BYTES",
                    ));
                }
                Ok(bytes.to_vec())
            },
        )?;
        charge_plist_bytes(ctx, budget, bytes.len())?;
        return Ok(PlistValue::Data(bytes));
    }
    if val.is_array() {
        if val.is_proxy() {
            return Err(Exception::throw_type(
                ctx,
                "plist array must not be a Proxy",
            ));
        }
        let arr = val
            .as_array()
            .ok_or_else(|| Exception::throw_type(ctx, "invalid array in plist value"))?;
        let len = arr.len();
        if len > MAX_PLIST_OBJECTS {
            return Err(throw_coded_error(
                ctx,
                None,
                "VAEL_DARWIN_LIMIT_EXCEEDED",
                "plist array exceeds MAX_PLIST_OBJECTS",
            ));
        }
        // Reject ANY extra own properties beyond indices
        // `0..len`, `"length"`, and the exact anti-thenable shield
        // (`shield_then_obj`): an own NON-ENUMERABLE,
        // NON-ACCESSOR `then` data property whose value is
        // `undefined` (decoded plist arrays carry one — without
        // this allowance `stringifyXml(parseXml(...))` broke on
        // every array). ANY other own string/symbol property —
        // enumerable or not, accessor or not — is rejected before
        // converting elements (parity with the V8 binding): a named
        // enumerable getter must never run and never be silently
        // dropped. Nothing here reads a property VALUE by key, so
        // no getter can run.
        //
        // Count gate (no key-string conversion): every JS `Array`
        // always has its own `"length"` property, so once every
        // index `0..len` is verified below to be an own data
        // property (no holes, no accessors — descriptor reads only,
        // preserving the sparse/accessor errors), a valid array has
        // exactly `len + 1` own properties, or `len + 2` with the
        // shield. `count_own_properties` counts string AND symbol
        // keys via `JS_GetOwnPropertyNames` without converting any
        // key to a JS value or Rust string — avoiding all Rust heap
        // allocations and JS string/atom copies (unlike
        // enumerating/converting property names) — and frees the
        // enumeration immediately, so keys of ANY length/encoding
        // (multibyte `"éééééé"`, huge 1 MiB keys) are rejected
        // without any key-string copy. This is not allocation-free
        // overall: QuickJS still allocates a temporary
        // `JSPropertyEnum` table inside `JS_GetOwnPropertyNames`
        // proportional to the own-property count, until
        // `vaeljs-quickjs-sys` exposes a native property-count C API.
        {
            let arr_obj = arr.as_object();
            for idx in 0..len {
                if own_array_element(
                    ctx,
                    arr,
                    idx as u32,
                    "plist array must not contain accessor properties",
                )?
                .is_none()
                {
                    return Err(Exception::throw_type(
                        ctx,
                        "plist arrays must not be sparse",
                    ));
                }
            }
            let prop_count = count_own_properties(ctx, arr_obj)?;
            let valid = if prop_count == len + 1 {
                true
            } else if prop_count == len + 2 {
                // Allow ONLY the exact shield shape (own
                // non-enumerable, non-accessor `then: undefined`);
                // descriptor read never invokes a getter.
                is_own_non_enumerable_then_undefined(ctx, arr_obj)?
            } else {
                false
            };
            if !valid {
                return Err(Exception::throw_type(
                    ctx,
                    "plist array must not contain extra properties",
                ));
            }
        }
        // Charge container entry overhead BEFORE pushing elements.
        charge_plist_bytes(
            ctx,
            budget,
            len.saturating_mul(std::mem::size_of::<PlistValue>()),
        )?;
        let mut items = Vec::with_capacity(len);
        for idx in 0..len {
            let elem = own_array_element(
                ctx,
                arr,
                idx as u32,
                "plist array must not contain accessor properties",
            )?
            .ok_or_else(|| Exception::throw_type(ctx, "plist arrays must not be sparse"))?;
            items.push(js_to_plist_value(ctx, &elem, depth + 1, objects, budget)?);
        }
        return Ok(PlistValue::Array(items));
    }
    if val.is_object() {
        if !is_plain_object_class(ctx, val)? {
            return Err(Exception::throw_type(
                ctx,
                "unsupported object type in plist value",
            ));
        }
        let mut dict = BTreeMap::new();
        // Keys are length-checked against the LIVE remaining budget
        // (recomputed from the budget cell on every iteration,
        // never snapshotted at dictionary entry) BEFORE conversion.
        parse_options_with_key_limit(
            ctx,
            Some(val),
            "plist value contains an unsupported type",
            || MAX_PLIST_BYTES.saturating_sub(budget.get()),
            "VAEL_DARWIN_LIMIT_EXCEEDED",
            |ctx, k, v| {
                // Charge this key's bytes AND entry overhead BEFORE
                // recursively converting its value.
                charge_plist_bytes(
                    ctx,
                    budget,
                    k.len().saturating_add(std::mem::size_of::<PlistValue>()),
                )?;
                let converted = js_to_plist_value(ctx, v, depth + 1, objects, budget)?;
                dict.insert(k.to_owned(), converted);
                Ok(())
            },
        )?;
        return Ok(PlistValue::Dict(dict));
    }

    Err(Exception::throw_type(
        ctx,
        "unsupported JavaScript value in plist",
    ))
}

fn plist_value_to_js<'js>(ctx: &Ctx<'js>, val: PlistValue) -> Result<Value<'js>> {
    match val {
        PlistValue::String(s) => Ok(rquickjs::String::from_str(ctx.clone(), &s)?.into_value()),
        PlistValue::Integer(i) => {
            // Reject rather than silently round beyond 2^53-1 (DARWIN-21).
            if i.unsigned_abs() > 9_007_199_254_740_991 {
                return Err(throw_coded_error(
                    ctx,
                    None,
                    "VAEL_DARWIN_INVALID_FORMAT",
                    "plist integer exceeds Number.MAX_SAFE_INTEGER",
                ));
            }
            Ok(Value::new_float(ctx.clone(), i as f64))
        }
        PlistValue::Real(r) => Ok(Value::new_float(ctx.clone(), r)),
        PlistValue::Boolean(b) => Ok(Value::new_bool(ctx.clone(), b)),
        PlistValue::Data(bytes) => {
            let val = TypedArray::<u8>::new_copy(ctx.clone(), &bytes)?.into_value();
            shield_then_value(ctx, &val)?;
            Ok(val)
        }
        PlistValue::Date(apple_secs) => {
            let ms = apple_secs_to_js_ms(apple_secs).unwrap_or(f64::NAN);
            if !ms.is_finite() || ms.abs() > 8.64e15 {
                return Err(throw_coded_error(
                    ctx,
                    None,
                    "VAEL_DARWIN_INVALID_FORMAT",
                    "plist date is out of JavaScript Date range",
                ));
            }
            let date_val = new_js_date(ctx, ms)?;
            // Shield against inherited `then` assimilation at
            // Promise resolution (see `shield_then_value`).
            shield_then_value(ctx, &date_val)?;
            Ok(date_val)
        }
        PlistValue::Array(items) => {
            let arr = Array::new(ctx.clone())?;
            shield_then_obj(ctx, arr.as_object())?;
            for (idx, item) in items.into_iter().enumerate() {
                let js_item = plist_value_to_js(ctx, item)?;
                arr.as_object().prop(
                    idx as u32,
                    Property::from(js_item)
                        .writable()
                        .enumerable()
                        .configurable(),
                )?;
            }
            Ok(arr.into_value())
        }
        PlistValue::Dict(map) => {
            let obj = new_null_obj(ctx)?;
            for (k, v) in map {
                let js_v = plist_value_to_js(ctx, v)?;
                obj.prop(
                    k.as_str(),
                    Property::from(js_v).writable().enumerable().configurable(),
                )?;
            }
            Ok(obj.into_value())
        }
    }
}

fn read_plist_path<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<String> {
    let p = read_strict_str_with_invalid_code(
        ctx,
        val,
        "path must be a string",
        MAX_STRING_ARG_BYTES,
        "VAEL_DARWIN_LIMIT_EXCEEDED",
        "VAEL_DARWIN_INVALID_FORMAT",
    )?;
    if p.contains('\0') {
        return Err(Exception::throw_type(
            ctx,
            "path must not contain NUL bytes",
        ));
    }
    Ok(p)
}

pub(crate) fn plist_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let is_available = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            Ok(true)
        },
    )?;
    define_method(&obj, "isAvailable", is_available, 0)?;

    let parse = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "parse takes 1 argument"));
            }
            let input = &args.0[0];
            let decoded = if input.is_string() {
                let s = read_strict_str_with_invalid_code(
                    &ctx,
                    input,
                    "input must be a string or Uint8Array",
                    MAX_PLIST_BYTES,
                    "VAEL_DARWIN_LIMIT_EXCEEDED",
                    "VAEL_DARWIN_INVALID_FORMAT",
                )?;
                plist::parse_plist(s.as_bytes()).map_err(|e| throw_plist_err(&ctx, &e))?
            } else {
                with_uint8_array_bytes_non_shared(
                    &ctx,
                    input,
                    "input must be a string or Uint8Array",
                    |bytes| {
                        if bytes.len() > MAX_PLIST_BYTES {
                            return Err(throw_coded_error(
                                &ctx,
                                None,
                                "VAEL_DARWIN_LIMIT_EXCEEDED",
                                "plist exceeds MAX_PLIST_BYTES",
                            ));
                        }
                        plist::parse_plist(bytes).map_err(|e| throw_plist_err(&ctx, &e))
                    },
                )?
            };
            plist_value_to_js(&ctx, decoded)
        },
    )?;
    define_method(&obj, "parse", parse, 1)?;

    let parse_xml = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "parseXml takes 1 argument"));
            }
            let xml = read_strict_str_with_invalid_code(
                &ctx,
                &args.0[0],
                "xml must be a string",
                MAX_PLIST_BYTES,
                "VAEL_DARWIN_LIMIT_EXCEEDED",
                "VAEL_DARWIN_INVALID_FORMAT",
            )?;
            let decoded = plist::parse_xml_plist(&xml).map_err(|e| throw_plist_err(&ctx, &e))?;
            plist_value_to_js(&ctx, decoded)
        },
    )?;
    define_method(&obj, "parseXml", parse_xml, 1)?;

    let parse_binary = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "parseBinary takes 1 argument"));
            }
            let decoded = with_uint8_array_bytes_non_shared(
                &ctx,
                &args.0[0],
                "bytes must be a Uint8Array",
                |bytes| {
                    if bytes.len() > MAX_PLIST_BYTES {
                        return Err(throw_coded_error(
                            &ctx,
                            None,
                            "VAEL_DARWIN_LIMIT_EXCEEDED",
                            "plist exceeds MAX_PLIST_BYTES",
                        ));
                    }
                    plist::parse_binary_plist(bytes).map_err(|e| throw_plist_err(&ctx, &e))
                },
            )?;
            plist_value_to_js(&ctx, decoded)
        },
    )?;
    define_method(&obj, "parseBinary", parse_binary, 1)?;

    let stringify_xml = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<String> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "stringifyXml takes 1 argument"));
            }
            let mut objects = 0usize;
            let budget = std::cell::Cell::new(0usize);
            let pv = js_to_plist_value(&ctx, &args.0[0], 0, &mut objects, &budget)?;
            plist::to_xml(&pv).map_err(|e| throw_plist_err(&ctx, &e))
        },
    )?;
    define_method(&obj, "stringifyXml", stringify_xml, 1)?;

    let encode_binary = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "encodeBinary takes 1 argument"));
            }
            let mut objects = 0usize;
            let budget = std::cell::Cell::new(0usize);
            let pv = js_to_plist_value(&ctx, &args.0[0], 0, &mut objects, &budget)?;
            let bytes = plist::to_binary(&pv).map_err(|e| throw_plist_err(&ctx, &e))?;
            let val = TypedArray::<u8>::new_copy(ctx.clone(), &bytes)?.into_value();
            shield_then_value(&ctx, &val)?;
            Ok(val)
        },
    )?;
    define_method(&obj, "encodeBinary", encode_binary, 1)?;

    let read_file = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "readFile takes 1 argument"));
                }
                let path = read_plist_path(ctx, &args.0[0])?;
                if !plist_fs_allowed(ctx) {
                    return Err(throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNSUPPORTED_PLATFORM",
                        "plist filesystem operations are not available in wasm32/virtual-fs mode",
                    ));
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let pb = std::path::PathBuf::from(path);
                    super::run_async(
                        ctx,
                        "VAEL_DARWIN_SYSTEM",
                        move || plist::read_file(&pb).map_err(PlistIoErrWrapper),
                        plist_value_to_js,
                    )
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = path;
                    Err(throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNSUPPORTED_PLATFORM",
                        "plist filesystem operations are not available in wasm32 mode",
                    ))
                }
            })
        },
    )?;
    define_method(&obj, "readFile", read_file, 1)?;

    let read_file_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "readFileSync takes 1 argument"));
            }
            let path = read_plist_path(&ctx, &args.0[0])?;
            if !plist_fs_allowed(&ctx) {
                return Err(throw_coded_error(
                    &ctx,
                    None,
                    "VAEL_UNSUPPORTED_PLATFORM",
                    "plist filesystem operations are not available in wasm32/virtual-fs mode",
                ));
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let pb = std::path::PathBuf::from(path);
                let val = plist::read_file(&pb).map_err(|e| throw_plist_io_err(&ctx, e))?;
                plist_value_to_js(&ctx, val)
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = path;
                Err(throw_coded_error(
                    &ctx,
                    None,
                    "VAEL_UNSUPPORTED_PLATFORM",
                    "plist filesystem operations are not available in wasm32 mode",
                ))
            }
        },
    )?;
    define_method(&obj, "readFileSync", read_file_sync, 1)?;

    let write_xml_file = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 2 {
                    return Err(Exception::throw_type(ctx, "writeXmlFile takes 2 arguments"));
                }
                let path = read_plist_path(ctx, &args.0[0])?;
                let mut objects = 0usize;
                let budget = std::cell::Cell::new(0usize);
                let val = js_to_plist_value(ctx, &args.0[1], 0, &mut objects, &budget)?;
                if !plist_fs_allowed(ctx) {
                    return Err(throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNSUPPORTED_PLATFORM",
                        "plist filesystem operations are not available in wasm32/virtual-fs mode",
                    ));
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let pb = std::path::PathBuf::from(path);
                    super::run_async(
                        ctx,
                        "VAEL_DARWIN_SYSTEM",
                        move || plist::write_xml_file(&pb, &val).map_err(PlistIoErrWrapper),
                        |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                    )
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = (path, val);
                    Err(throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNSUPPORTED_PLATFORM",
                        "plist filesystem operations are not available in wasm32 mode",
                    ))
                }
            })
        },
    )?;
    define_method(&obj, "writeXmlFile", write_xml_file, 2)?;

    let write_xml_file_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "writeXmlFileSync takes 2 arguments",
                ));
            }
            let path = read_plist_path(&ctx, &args.0[0])?;
            let mut objects = 0usize;
            let budget = std::cell::Cell::new(0usize);
            let val = js_to_plist_value(&ctx, &args.0[1], 0, &mut objects, &budget)?;
            if !plist_fs_allowed(&ctx) {
                return Err(throw_coded_error(
                    &ctx,
                    None,
                    "VAEL_UNSUPPORTED_PLATFORM",
                    "plist filesystem operations are not available in wasm32/virtual-fs mode",
                ));
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let pb = std::path::PathBuf::from(path);
                plist::write_xml_file(&pb, &val).map_err(|e| throw_plist_io_err(&ctx, e))?;
                Ok(Value::new_undefined(ctx))
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = (path, val);
                Err(throw_coded_error(
                    &ctx,
                    None,
                    "VAEL_UNSUPPORTED_PLATFORM",
                    "plist filesystem operations are not available in wasm32 mode",
                ))
            }
        },
    )?;
    define_method(&obj, "writeXmlFileSync", write_xml_file_sync, 2)?;

    let write_binary_file = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 2 {
                    return Err(Exception::throw_type(
                        ctx,
                        "writeBinaryFile takes 2 arguments",
                    ));
                }
                let path = read_plist_path(ctx, &args.0[0])?;
                let mut objects = 0usize;
                let budget = std::cell::Cell::new(0usize);
                let val = js_to_plist_value(ctx, &args.0[1], 0, &mut objects, &budget)?;
                if !plist_fs_allowed(ctx) {
                    return Err(throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNSUPPORTED_PLATFORM",
                        "plist filesystem operations are not available in wasm32/virtual-fs mode",
                    ));
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let pb = std::path::PathBuf::from(path);
                    super::run_async(
                        ctx,
                        "VAEL_DARWIN_SYSTEM",
                        move || plist::write_binary_file(&pb, &val).map_err(PlistIoErrWrapper),
                        |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                    )
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = (path, val);
                    Err(throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNSUPPORTED_PLATFORM",
                        "plist filesystem operations are not available in wasm32 mode",
                    ))
                }
            })
        },
    )?;
    define_method(&obj, "writeBinaryFile", write_binary_file, 2)?;

    let write_binary_file_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "writeBinaryFileSync takes 2 arguments",
                ));
            }
            let path = read_plist_path(&ctx, &args.0[0])?;
            let mut objects = 0usize;
            let budget = std::cell::Cell::new(0usize);
            let val = js_to_plist_value(&ctx, &args.0[1], 0, &mut objects, &budget)?;
            if !plist_fs_allowed(&ctx) {
                return Err(throw_coded_error(
                    &ctx,
                    None,
                    "VAEL_UNSUPPORTED_PLATFORM",
                    "plist filesystem operations are not available in wasm32/virtual-fs mode",
                ));
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let pb = std::path::PathBuf::from(path);
                plist::write_binary_file(&pb, &val).map_err(|e| throw_plist_io_err(&ctx, e))?;
                Ok(Value::new_undefined(ctx))
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = (path, val);
                Err(throw_coded_error(
                    &ctx,
                    None,
                    "VAEL_UNSUPPORTED_PLATFORM",
                    "plist filesystem operations are not available in wasm32 mode",
                ))
            }
        },
    )?;
    define_method(&obj, "writeBinaryFileSync", write_binary_file_sync, 2)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) struct DarwinPlistModule;

impl ModuleDef for DarwinPlistModule {
    fn declare<'js>(decl: &rquickjs::module::Declarations<'js>) -> Result<()> {
        for name in PLIST_EXPORTS {
            decl.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        crate::vael::export_platform_builtin(ctx, exports, PLIST_SPECIFIER, PLIST_EXPORTS)
    }
}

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

#[cfg(test)]
mod plist_array_extra_property_tests {
    /// R14: under a tight `with_memory_limit`, an array carrying a
    /// multibyte extra key (`"éééééé"`: 6 UTF-16 units, 12 UTF-8
    /// bytes) or a symbol extra key must be rejected cleanly with
    /// the extra-properties `TypeError` — the no-key-conversion
    /// `count_own_properties` gate converts no key string, hits no
    /// OOM, and loses no pending exception (the context stays usable
    /// for a subsequent valid call in the same run).
    #[test]
    fn multibyte_extra_property_rejected_under_tight_memory_limit() {
        use crate::{Runtime, RuntimeOptions};

        let mut runtime =
            Runtime::with_options(RuntimeOptions::new().with_memory_limit(8 * 1024 * 1024))
                .expect("runtime under tight memory limit");
        runtime
            .run_source(
                "plist-extra-property.mjs",
                r#"
import { stringifyXml, encodeBinary } from "vael:darwin/plist";

function expectExtraPropertiesRejection(label, attempt) {
  try {
    attempt();
  } catch (err) {
    if (!(err instanceof TypeError)) {
      throw new Error(`${label}: expected TypeError, got ${String(err)}`);
    }
    if (!String(err.message).includes("extra properties")) {
      throw new Error(`${label}: unexpected message: ${String(err.message)}`);
    }
    return;
  }
  throw new Error(`${label}: extra property must be rejected`);
}

const multibyte = [1];
multibyte["éééééé"] = 1;
expectExtraPropertiesRejection("multibyte stringifyXml", () => stringifyXml(multibyte));
expectExtraPropertiesRejection("multibyte encodeBinary", () => encodeBinary(multibyte));

const symbolKeyed = [1];
symbolKeyed[Symbol("x")] = 1;
expectExtraPropertiesRejection("symbol stringifyXml", () => stringifyXml(symbolKeyed));

// The rejected exceptions above must not poison the context: a
// subsequent valid conversion in the same run still succeeds.
const xml = stringifyXml([1, 2]);
if (!xml.includes("<integer>1</integer>") || !xml.includes("<integer>2</integer>")) {
  throw new Error(`valid array must still convert after rejection: ${xml}`);
}
"#,
            )
            .expect("multibyte/symbol extra properties must reject cleanly under tight limit");
    }
}
