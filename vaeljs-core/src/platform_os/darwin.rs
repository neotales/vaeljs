//! V8 ops for `vael:darwin/keychain`, `vael:darwin/plist`, and
//! `vael:darwin/launchd`.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::darwin::keychain::{self, KeychainItem, KeychainOptions};
use vaeljs_std::darwin::launchd::{self, Domain, LaunchdJob, LaunchdPlistSpec, LaunchdStatus};
use vaeljs_std::darwin::plist::{
    self, MAX_PLIST_BYTES, MAX_PLIST_DEPTH, MAX_PLIST_OBJECTS, PlistError, PlistIoError, PlistValue,
};
use vaeljs_std::darwin::{DarwinError, DarwinErrorCode};
use zeroize::Zeroizing;

use super::{
    BindingError, JsInput, JsOutcome, MAX_SAFE_INTEGER_F64, MAX_STRING_ARG_BYTES, OptStrArg,
    ParseV8Input, PlatformOsState, SecretBytesArg, StrArg, ToV8Payload, bytes_to_v8, freeze_val,
    null_obj, own_descriptor_field, parse_options_v8, read_bool, read_str, read_str_with_code,
    read_uint8_array_with_code, run_blocking, set_i64_num, set_opt_i64_num, set_opt_str, set_prop,
    set_str, set_u64_num,
};

const APPLE_EPOCH_UNIX_OFFSET_SECS: f64 = 978_307_200.0;
const MAX_LAUNCHD_ARGS: usize = 4_096;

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

struct KeychainOptsArg(KeychainOptions);
impl ParseV8Input for KeychainOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut opts = KeychainOptions::default();
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "label" => {
                        opts.label = Some(read_str(
                            scope,
                            v,
                            "label must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "comment" => {
                        opts.comment = Some(read_str(
                            scope,
                            v,
                            "comment must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "accessGroup" => {
                        opts.access_group = Some(read_str(
                            scope,
                            v,
                            "accessGroup must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    _ => return Err(BindingError::Type("unknown property in KeychainOptions")),
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
    }
}

fn parse_domain_str(s: &str) -> Result<Domain, DarwinError> {
    if s == "system" {
        return Ok(Domain::System);
    }
    if let Some(rest) = s.strip_prefix("gui/")
        && let Ok(uid) = rest.parse::<u32>()
    {
        return Ok(Domain::Gui(uid));
    }
    if let Some(rest) = s.strip_prefix("user/")
        && let Ok(uid) = rest.parse::<u32>()
    {
        return Ok(Domain::User(uid));
    }
    Err(DarwinError::InvalidInput(
        "launchd domain must be 'system', 'gui/<uid>', or 'user/<uid>'",
    ))
}

struct DomainArg(Result<Domain, DarwinError>);
impl ParseV8Input for DomainArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let s = read_str(scope, val, "domain must be a string", 64)?;
        Ok(Self(parse_domain_str(&s)))
    }
}

struct OptDomainArg(Result<Option<Domain>, DarwinError>);
impl ParseV8Input for OptDomainArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_undefined() {
            return Ok(Self(Ok(None)));
        }
        let s = read_str(scope, val, "domain must be a string", 64)?;
        Ok(Self(parse_domain_str(&s).map(Some)))
    }
}

struct OptBoolArg(bool);
impl ParseV8Input for OptBoolArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_undefined() {
            Ok(Self(false))
        } else {
            read_bool(scope, val, "killExisting must be a boolean").map(Self)
        }
    }
}

struct LaunchdSpecArg(LaunchdPlistSpec);
impl ParseV8Input for LaunchdSpecArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut label: Option<String> = None;
        let mut program_arguments: Option<Vec<String>> = None;
        let mut working_directory: Option<String> = None;
        let mut environment_variables = BTreeMap::new();
        let mut run_at_load: Option<bool> = None;
        let mut keep_alive: Option<bool> = None;
        let mut standard_out_path: Option<String> = None;
        let mut standard_error_path: Option<String> = None;
        let mut user_name: Option<String> = None;
        let mut group_name: Option<String> = None;

        parse_options_v8(
            scope,
            val,
            false,
            "spec must be a plain object",
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "label" => {
                        label = Some(read_str(
                            scope,
                            v,
                            "label must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "programArguments" => {
                        if !v.is_array() || v.is_proxy() {
                            return Err(BindingError::Type("programArguments must be an array"));
                        }
                        let arr = v8::Local::<v8::Array>::try_from(v)
                            .map_err(|_| BindingError::Type("programArguments must be an array"))?;
                        let len = arr.length() as usize;
                        if len > MAX_LAUNCHD_ARGS {
                            return Err(BindingError::coded(
                                DarwinErrorCode::LimitExceeded.as_str(),
                                "programArguments exceeds maximum argument count",
                            ));
                        }
                        let mut out = Vec::with_capacity(len);
                        for idx in 0..arr.length() {
                            let Some(key) =
                                v8::Integer::new_from_unsigned(scope, idx).to_string(scope)
                            else {
                                return Err(BindingError::Type(
                                    "programArguments must be an array of strings",
                                ));
                            };
                            let key_name: v8::Local<'_, v8::Name> = key.into();
                            if !arr.has_own_property(scope, key_name).unwrap_or(false) {
                                return Err(BindingError::Type(
                                    "programArguments must be a dense array",
                                ));
                            }
                            let Some(desc_val) = arr.get_own_property_descriptor(scope, key_name)
                            else {
                                return Err(BindingError::Type(
                                    "programArguments must be an array of strings",
                                ));
                            };
                            let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
                                return Err(BindingError::Type(
                                    "programArguments must be an array of strings",
                                ));
                            };
                            if own_descriptor_field(scope, desc, "get")?.is_some()
                                || own_descriptor_field(scope, desc, "set")?.is_some()
                            {
                                return Err(BindingError::Type(
                                    "programArguments must not contain accessor properties",
                                ));
                            }
                            let elem = own_descriptor_field(scope, desc, "value")?
                                .unwrap_or_else(|| v8::undefined(scope).into());
                            out.push(read_str(
                                scope,
                                elem,
                                "programArguments elements must be strings",
                                MAX_STRING_ARG_BYTES,
                            )?);
                        }
                        program_arguments = Some(out);
                    }
                    "workingDirectory" => {
                        working_directory = Some(read_str(
                            scope,
                            v,
                            "workingDirectory must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "environmentVariables" => {
                        parse_options_v8(
                            scope,
                            v,
                            false,
                            "environmentVariables must be a plain object",
                            |scope, ek, ev| {
                                if ev.is_undefined() {
                                    return Ok(());
                                }
                                let val_str = read_str(
                                    scope,
                                    ev,
                                    "environmentVariables values must be strings",
                                    MAX_STRING_ARG_BYTES,
                                )?;
                                environment_variables.insert(ek.to_owned(), val_str);
                                Ok(())
                            },
                        )?;
                    }
                    "runAtLoad" => {
                        run_at_load = Some(read_bool(scope, v, "runAtLoad must be a boolean")?);
                    }
                    "keepAlive" => {
                        keep_alive = Some(read_bool(scope, v, "keepAlive must be a boolean")?);
                    }
                    "standardOutPath" => {
                        standard_out_path = Some(read_str(
                            scope,
                            v,
                            "standardOutPath must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "standardErrorPath" => {
                        standard_error_path = Some(read_str(
                            scope,
                            v,
                            "standardErrorPath must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "userName" => {
                        user_name = Some(read_str(
                            scope,
                            v,
                            "userName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "groupName" => {
                        group_name = Some(read_str(
                            scope,
                            v,
                            "groupName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    _ => return Err(BindingError::Type("unknown property in LaunchdPlistSpec")),
                }
                Ok(())
            },
        )?;

        let label = label.ok_or(BindingError::Type("spec.label must be a string"))?;
        let program_arguments = program_arguments
            .ok_or(BindingError::Type("spec.programArguments must be an array"))?;

        Ok(Self(LaunchdPlistSpec {
            label,
            program_arguments,
            working_directory,
            environment_variables,
            run_at_load,
            keep_alive,
            standard_out_path,
            standard_error_path,
            user_name,
            group_name,
        }))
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
        let s = read_str(scope, val, "path must be a string", MAX_STRING_ARG_BYTES)?;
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
        v8_to_plist_value(scope, val, 0, &mut objects).map(Self)
    }
}

fn v8_to_plist_value<'s>(
    scope: &v8::PinScope<'s, '_>,
    val: v8::Local<'s, v8::Value>,
    depth: usize,
    objects: &mut usize,
) -> Result<PlistValue, BindingError> {
    if depth > MAX_PLIST_DEPTH {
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

    if val.is_string() {
        let s = read_str_with_code(
            scope,
            val,
            "plist string must be a string",
            MAX_PLIST_BYTES,
            DarwinErrorCode::LimitExceeded.as_str(),
            DarwinErrorCode::InvalidFormat.as_str(),
        )?;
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
        let apple_secs = (ms / 1000.0) - APPLE_EPOCH_UNIX_OFFSET_SECS;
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
            items.push(v8_to_plist_value(scope, elem, depth + 1, objects)?);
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
        parse_options_v8(
            scope,
            val,
            false,
            "plist value contains an unsupported type",
            |scope, k, v| {
                let converted = v8_to_plist_value(scope, v, depth + 1, objects)?;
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
        PlistValue::String(s) => Ok(v8::String::new(scope, &s)
            .map(Into::into)
            .unwrap_or_else(|| v8::String::empty(scope).into())),
        PlistValue::Integer(i) => Ok(v8::Number::new(scope, i as f64).into()),
        PlistValue::Real(r) => Ok(v8::Number::new(scope, r).into()),
        PlistValue::Boolean(b) => Ok(v8::Boolean::new(scope, b).into()),
        PlistValue::Data(bytes) => bytes_to_v8(scope, bytes),
        PlistValue::Date(apple_secs) => {
            let ms = (apple_secs + APPLE_EPOCH_UNIX_OFFSET_SECS) * 1000.0;
            if !ms.is_finite() || ms.abs() > 8.64e15 {
                return Err(BindingError::coded(
                    DarwinErrorCode::InvalidFormat.as_str(),
                    "plist date is out of JavaScript Date range",
                ));
            }
            v8::Date::new(scope, ms).map(Into::into).ok_or_else(|| {
                BindingError::coded(
                    DarwinErrorCode::InvalidFormat.as_str(),
                    "plist date is out of JavaScript Date range",
                )
            })
        }
        PlistValue::Array(items) => {
            let mut elems = Vec::with_capacity(items.len());
            for item in items {
                elems.push(plist_value_to_v8(scope, item)?);
            }
            Ok(v8::Array::new_with_elements(scope, &elems).into())
        }
        PlistValue::Dict(map) => {
            let obj = v8::Object::new(scope);
            for (k, v) in map {
                let val_v8 = plist_value_to_v8(scope, v)?;
                set_prop(scope, obj, &k, val_v8);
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

impl ToV8Payload for Vec<KeychainItem> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|item| {
                let obj = null_obj(scope);
                set_str(scope, obj, "service", &item.service);
                set_str(scope, obj, "account", &item.account);
                set_opt_str(scope, obj, "label", item.label.as_deref());
                set_opt_str(scope, obj, "comment", item.comment.as_deref());
                set_opt_str(scope, obj, "accessGroup", item.access_group.as_deref());
                freeze_val(scope, obj)
            })
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

impl ToV8Payload for Vec<LaunchdJob> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|job| {
                let obj = null_obj(scope);
                match job.pid {
                    Some(p) => set_u64_num(scope, obj, "pid", u64::from(p)),
                    None => set_prop(scope, obj, "pid", v8::null(scope).into()),
                }
                set_i64_num(scope, obj, "status", i64::from(job.status));
                set_str(scope, obj, "label", &job.label);
                freeze_val(scope, obj)
            })
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

impl ToV8Payload for LaunchdStatus {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let obj = null_obj(scope);
        set_str(scope, obj, "label", &self.label);
        set_str(scope, obj, "state", &self.state);
        match self.pid {
            Some(p) => set_u64_num(scope, obj, "pid", u64::from(p)),
            None => set_prop(scope, obj, "pid", v8::null(scope).into()),
        }
        set_opt_i64_num(
            scope,
            obj,
            "lastExitCode",
            self.last_exit_code.map(i64::from),
        );
        set_opt_str(scope, obj, "program", self.program.as_deref());
        set_opt_str(scope, obj, "path", self.path.as_deref());
        let props = super::freeze_str_map(scope, &self.properties);
        set_prop(scope, obj, "properties", props);
        Ok(freeze_val(scope, obj))
    }
}

// ---------- vael:darwin/keychain ----------

#[op2(fast)]
fn op_vael_darwin_keychain_is_available() -> bool {
    keychain::is_available()
}

#[op2]
fn op_vael_darwin_keychain_get_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    JsOutcome::from_res(keychain::get_secret(&svc, &acct, Some(&opts)))
}

#[op2]
async fn op_vael_darwin_keychain_get_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        keychain::get_secret(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_darwin_keychain_get_secret_string_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    JsOutcome::from_res(keychain::get_secret_string(&svc, &acct, Some(&opts)))
}

#[op2]
async fn op_vael_darwin_keychain_get_secret_string(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        keychain::get_secret_string(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_darwin_keychain_save_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] secret: JsInput<SecretBytesArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<()> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let sec = match secret.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SecretBytesArg(b)) => b,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    JsOutcome::from_res(keychain::save_secret(&svc, &acct, &sec, Some(&opts)))
}

#[op2]
async fn op_vael_darwin_keychain_save_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] secret: JsInput<SecretBytesArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<()> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let sec = match secret.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SecretBytesArg(b)) => b,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        keychain::save_secret(&svc, &acct, &sec, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_darwin_keychain_remove_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<bool> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    JsOutcome::from_res(keychain::remove_secret(&svc, &acct, Some(&opts)))
}

#[op2]
async fn op_vael_darwin_keychain_remove_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<bool> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        keychain::remove_secret(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_darwin_keychain_list_secrets_sync(
    #[scoped] service: JsInput<OptStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Vec<KeychainItem>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptStrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    JsOutcome::from_res(keychain::list_secrets(svc.as_deref(), Some(&opts)))
}

#[op2]
async fn op_vael_darwin_keychain_list_secrets(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<OptStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Vec<KeychainItem>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptStrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        keychain::list_secrets(svc.as_deref(), Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_darwin_keychain_list_accounts_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Vec<String>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    JsOutcome::from_res(keychain::list_accounts(&svc, Some(&opts)))
}

#[op2]
async fn op_vael_darwin_keychain_list_accounts(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Vec<String>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeychainOptsArg(o)) => o,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        keychain::list_accounts(&svc, Some(&opts))
    })
    .await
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

// ---------- vael:darwin/launchd ----------

#[op2(fast)]
fn op_vael_darwin_launchd_is_available() -> bool {
    launchd::is_available()
}

#[op2]
fn op_vael_darwin_launchd_list_sync(
    #[scoped] domain: JsInput<OptDomainArg>,
) -> JsOutcome<Vec<LaunchdJob>> {
    match domain.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(OptDomainArg(r)) => match r {
            Ok(d) => JsOutcome::from_res(launchd::list(d)),
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
async fn op_vael_darwin_launchd_list(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<OptDomainArg>,
) -> JsOutcome<Vec<LaunchdJob>> {
    match domain.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(OptDomainArg(r)) => match r {
            Ok(d) => {
                run_blocking(state, DarwinErrorCode::System.as_str(), move || {
                    launchd::list(d)
                })
                .await
            }
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
fn op_vael_darwin_launchd_status_sync(
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
) -> JsOutcome<LaunchdStatus> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(launchd::status(d, &l))
}

#[op2]
async fn op_vael_darwin_launchd_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
) -> JsOutcome<LaunchdStatus> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        launchd::status(d, &l)
    })
    .await
}

#[op2]
fn op_vael_darwin_launchd_bootstrap_sync(
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] plist_path: JsInput<PlistPathArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let p = match plist_path.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistPathArg(s)) => s,
    };
    JsOutcome::from_res(launchd::bootstrap(d, &PathBuf::from(p)))
}

#[op2]
async fn op_vael_darwin_launchd_bootstrap(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] plist_path: JsInput<PlistPathArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let p = match plist_path.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(PlistPathArg(s)) => s,
    };
    let pb = PathBuf::from(p);
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        launchd::bootstrap(d, &pb)
    })
    .await
}

#[op2]
fn op_vael_darwin_launchd_bootout_sync(
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(launchd::bootout(d, &l))
}

#[op2]
async fn op_vael_darwin_launchd_bootout(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        launchd::bootout(d, &l)
    })
    .await
}

#[op2]
fn op_vael_darwin_launchd_kickstart_sync(
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
    #[scoped] kill_existing: JsInput<OptBoolArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let k = match kill_existing.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptBoolArg(b)) => b,
    };
    JsOutcome::from_res(launchd::kickstart(d, &l, k))
}

#[op2]
async fn op_vael_darwin_launchd_kickstart(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
    #[scoped] kill_existing: JsInput<OptBoolArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let k = match kill_existing.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptBoolArg(b)) => b,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        launchd::kickstart(d, &l, k)
    })
    .await
}

#[op2]
fn op_vael_darwin_launchd_enable_sync(
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(launchd::enable(d, &l))
}

#[op2]
async fn op_vael_darwin_launchd_enable(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        launchd::enable(d, &l)
    })
    .await
}

#[op2]
fn op_vael_darwin_launchd_disable_sync(
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(launchd::disable(d, &l))
}

#[op2]
async fn op_vael_darwin_launchd_disable(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<StrArg>,
) -> JsOutcome<()> {
    let d = match domain.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DomainArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        launchd::disable(d, &l)
    })
    .await
}

#[op2]
fn op_vael_darwin_launchd_render_plist(
    #[scoped] spec: JsInput<LaunchdSpecArg>,
) -> JsOutcome<BytesPayload> {
    match spec.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(LaunchdSpecArg(s)) => JsOutcome::from_res(launchd::render_plist(&s).map(BytesPayload)),
    }
}

#[op2]
fn op_vael_darwin_launchd_parse_list(
    #[scoped] text: JsInput<StrArg>,
) -> JsOutcome<Vec<LaunchdJob>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(t)) => JsOutcome(Ok(launchd::parse_launchctl_list(&t))),
    }
}

#[op2]
fn op_vael_darwin_launchd_parse_print(
    #[scoped] label: JsInput<StrArg>,
    #[scoped] text: JsInput<StrArg>,
) -> JsOutcome<LaunchdStatus> {
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let t = match text.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome(Ok(launchd::parse_launchctl_print(&l, &t)))
}

deno_core::extension!(
    vaeljs_darwin,
    ops = [
        op_vael_darwin_keychain_is_available,
        op_vael_darwin_keychain_get_secret_sync,
        op_vael_darwin_keychain_get_secret,
        op_vael_darwin_keychain_get_secret_string_sync,
        op_vael_darwin_keychain_get_secret_string,
        op_vael_darwin_keychain_save_secret_sync,
        op_vael_darwin_keychain_save_secret,
        op_vael_darwin_keychain_remove_secret_sync,
        op_vael_darwin_keychain_remove_secret,
        op_vael_darwin_keychain_list_secrets_sync,
        op_vael_darwin_keychain_list_secrets,
        op_vael_darwin_keychain_list_accounts_sync,
        op_vael_darwin_keychain_list_accounts,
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
        op_vael_darwin_launchd_is_available,
        op_vael_darwin_launchd_list_sync,
        op_vael_darwin_launchd_list,
        op_vael_darwin_launchd_status_sync,
        op_vael_darwin_launchd_status,
        op_vael_darwin_launchd_bootstrap_sync,
        op_vael_darwin_launchd_bootstrap,
        op_vael_darwin_launchd_bootout_sync,
        op_vael_darwin_launchd_bootout,
        op_vael_darwin_launchd_kickstart_sync,
        op_vael_darwin_launchd_kickstart,
        op_vael_darwin_launchd_enable_sync,
        op_vael_darwin_launchd_enable,
        op_vael_darwin_launchd_disable_sync,
        op_vael_darwin_launchd_disable,
        op_vael_darwin_launchd_render_plist,
        op_vael_darwin_launchd_parse_list,
        op_vael_darwin_launchd_parse_print,
    ],
    state = |state| {
        state.put(PlatformOsState::capture());
    },
    docs = "macOS / Darwin host & pure-Rust plist ops behind `vael:darwin/keychain`, `vael:darwin/plist`, and `vael:darwin/launchd`."
);
