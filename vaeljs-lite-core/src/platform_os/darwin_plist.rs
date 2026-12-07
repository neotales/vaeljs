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
    read_strict_str,
};
use crate::native::{
    catch_to_rejected_promise, is_date, is_plain_object_class, is_uint8_array, own_array_element,
    parse_options, throw_coded_error, with_uint8_array_bytes_non_shared,
};

const APPLE_EPOCH_UNIX_OFFSET_SECS: f64 = 978_307_200.0;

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

fn js_to_plist_value<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    depth: usize,
    objects: &mut usize,
) -> Result<PlistValue> {
    if depth > MAX_PLIST_DEPTH {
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

    if val.is_string() {
        let s = read_strict_str(
            ctx,
            val,
            "plist string must be a string",
            MAX_PLIST_BYTES,
            "VAEL_DARWIN_LIMIT_EXCEEDED",
        )?;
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
        return Ok(PlistValue::Date(
            (ms / 1000.0) - APPLE_EPOCH_UNIX_OFFSET_SECS,
        ));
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
        let mut items = Vec::with_capacity(len);
        for idx in 0..len {
            let elem = own_array_element(
                ctx,
                arr,
                idx as u32,
                "plist array must not contain accessor properties",
            )?
            .ok_or_else(|| Exception::throw_type(ctx, "plist arrays must not be sparse"))?;
            items.push(js_to_plist_value(ctx, &elem, depth + 1, objects)?);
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
        parse_options(
            ctx,
            Some(val),
            "plist value contains an unsupported type",
            |ctx, k, v| {
                let converted = js_to_plist_value(ctx, v, depth + 1, objects)?;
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
        PlistValue::Integer(i) => Ok(Value::new_float(ctx.clone(), i as f64)),
        PlistValue::Real(r) => Ok(Value::new_float(ctx.clone(), r)),
        PlistValue::Boolean(b) => Ok(Value::new_bool(ctx.clone(), b)),
        PlistValue::Data(bytes) => {
            Ok(TypedArray::<u8>::new_copy(ctx.clone(), &bytes)?.into_value())
        }
        PlistValue::Date(apple_secs) => {
            let ms = (apple_secs + APPLE_EPOCH_UNIX_OFFSET_SECS) * 1000.0;
            if !ms.is_finite() || ms.abs() > 8.64e15 {
                return Err(throw_coded_error(
                    ctx,
                    None,
                    "VAEL_DARWIN_INVALID_FORMAT",
                    "plist date is out of JavaScript Date range",
                ));
            }
            new_js_date(ctx, ms)
        }
        PlistValue::Array(items) => {
            let arr = Array::new(ctx.clone())?;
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
            let obj = Object::new(ctx.clone())?;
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
    let p = read_strict_str(
        ctx,
        val,
        "path must be a string",
        MAX_STRING_ARG_BYTES,
        "VAEL_DARWIN_LIMIT_EXCEEDED",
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
                let s = read_strict_str(
                    &ctx,
                    input,
                    "input must be a string or Uint8Array",
                    MAX_PLIST_BYTES,
                    "VAEL_DARWIN_LIMIT_EXCEEDED",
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
            let xml = read_strict_str(
                &ctx,
                &args.0[0],
                "xml must be a string",
                MAX_PLIST_BYTES,
                "VAEL_DARWIN_LIMIT_EXCEEDED",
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
            let pv = js_to_plist_value(&ctx, &args.0[0], 0, &mut objects)?;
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
            let pv = js_to_plist_value(&ctx, &args.0[0], 0, &mut objects)?;
            let bytes = plist::to_binary(&pv).map_err(|e| throw_plist_err(&ctx, &e))?;
            Ok(TypedArray::<u8>::new_copy(ctx.clone(), &bytes)?.into_value())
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
                let val = js_to_plist_value(ctx, &args.0[1], 0, &mut objects)?;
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
            let val = js_to_plist_value(&ctx, &args.0[1], 0, &mut objects)?;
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
                let val = js_to_plist_value(ctx, &args.0[1], 0, &mut objects)?;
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
            let val = js_to_plist_value(&ctx, &args.0[1], 0, &mut objects)?;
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
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(obj) = state.darwin_plist.as_ref() else {
            return Err(throw_coded_error(
                ctx,
                None,
                "VAEL_UNSUPPORTED_PLATFORM",
                "module vael:darwin/plist is unavailable in this sandbox",
            ));
        };
        let object = obj.clone().restore(ctx)?;
        for name in PLIST_EXPORTS {
            let val: Value<'js> = object.get(*name)?;
            exports.export(*name, val)?;
        }
        Ok(())
    }
}
