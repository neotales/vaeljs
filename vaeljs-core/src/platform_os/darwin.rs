//! V8 ops for `vael:darwin/keychain`, `vael:darwin/plist`, and
//! `vael:darwin/launchd`.

#![forbid(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::darwin::keychain::{self, KeychainAccessible, KeychainItem, KeychainOptions};
use vaeljs_std::darwin::launchd::{self, Domain, LaunchdJob, LaunchdPlistSpec, LaunchdStatus};
use vaeljs_std::darwin::{DarwinError, DarwinErrorCode};
use zeroize::Zeroizing;

use super::{
    BindingError, JsInput, JsOutcome, MAX_STRING_ARG_BYTES, ParseV8Input, PlatformOsState,
    ToV8Payload, bytes_to_v8, freeze_str_map_checked, freeze_val, null_obj, own_descriptor_field,
    parse_options_v8, parse_options_v8_with_key_limit, read_bool, read_str_with_code,
    read_uint8_array_with_code, run_blocking, set_i64_num_checked, set_opt_i64_num_checked,
    set_opt_str_checked, set_prop_checked, set_str_checked, set_u64_num_checked, shield_then,
};

const MAX_LAUNCHD_ARGS: usize = 4_096;

/// Secret bytes with Darwin error codes (`VAEL_DARWIN_LIMIT_EXCEEDED`),
/// matching Lite and `keychain.d.ts` (DARWIN-09).
struct DarwinSecretBytesArg(zeroize::Zeroizing<Vec<u8>>);
impl ParseV8Input for DarwinSecretBytesArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_string() {
            let s = read_str_with_code(
                scope,
                val,
                "secret must be a string or Uint8Array",
                crate::platform_os::MAX_SECRET_ARG_BYTES,
                DarwinErrorCode::LimitExceeded.as_str(),
                DarwinErrorCode::InvalidInput.as_str(),
            )?;
            return Ok(Self(zeroize::Zeroizing::new(s.into_bytes())));
        }
        read_uint8_array_with_code(
            scope,
            val,
            "secret must be a string or Uint8Array",
            crate::platform_os::MAX_SECRET_ARG_BYTES,
            DarwinErrorCode::LimitExceeded.as_str(),
        )
        .map(|b| Self(zeroize::Zeroizing::new(b)))
    }
}

/// Darwin string read: size failures carry
/// `VAEL_DARWIN_LIMIT_EXCEEDED` and unpaired-surrogate failures
/// `VAEL_DARWIN_INVALID_INPUT`, matching Lite's `read_darwin_str`
/// on EVERY Darwin keychain/launchd option & secret string (the
/// generic `read_str` codes `VAEL_INVALID_ARGUMENT` instead).
fn read_darwin_str(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<String, BindingError> {
    read_str_with_code(
        scope,
        val,
        type_msg,
        max_bytes,
        DarwinErrorCode::LimitExceeded.as_str(),
        DarwinErrorCode::InvalidInput.as_str(),
    )
}

/// `StrArg` with Darwin error codes (see [`read_darwin_str`]).
struct DarwinStrArg(String);
impl ParseV8Input for DarwinStrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_darwin_str(
            scope,
            val,
            "argument must be a string",
            MAX_STRING_ARG_BYTES,
        )
        .map(Self)
    }
}

/// `OptStrArg` with Darwin error codes (see [`read_darwin_str`]).
struct DarwinOptStrArg(Option<String>);
impl ParseV8Input for DarwinOptStrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_undefined() || val.is_null() {
            Ok(Self(None))
        } else {
            read_darwin_str(
                scope,
                val,
                "argument must be a string",
                MAX_STRING_ARG_BYTES,
            )
            .map(Some)
            .map(Self)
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
            &["label", "comment", "accessGroup", "accessible"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "label" => {
                        opts.label = Some(read_darwin_str(
                            scope,
                            v,
                            "label must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "comment" => {
                        opts.comment = Some(read_darwin_str(
                            scope,
                            v,
                            "comment must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "accessGroup" => {
                        opts.access_group = Some(read_darwin_str(
                            scope,
                            v,
                            "accessGroup must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "accessible" => {
                        let s = read_darwin_str(
                            scope,
                            v,
                            "accessible must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        opts.accessible = Some(KeychainAccessible::parse(&s).map_err(|e| {
                            BindingError::coded(
                                DarwinErrorCode::InvalidInput.as_str(),
                                e.to_string(),
                            )
                        })?);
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
        let s = read_str_with_code(
            scope,
            val,
            "domain must be a string",
            64,
            DarwinErrorCode::InvalidInput.as_str(),
            DarwinErrorCode::InvalidInput.as_str(),
        )?;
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
        let s = read_str_with_code(
            scope,
            val,
            "domain must be a string",
            64,
            DarwinErrorCode::InvalidInput.as_str(),
            DarwinErrorCode::InvalidInput.as_str(),
        )?;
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

struct PlistPathArg(String);
impl ParseV8Input for PlistPathArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let s = read_darwin_str(scope, val, "path must be a string", MAX_STRING_ARG_BYTES)?;
        if s.contains('\0') {
            return Err(BindingError::Type("path must not contain NUL bytes"));
        }
        Ok(Self(s))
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
        // Cumulative aggregate cap across ALL rendered strings,
        // charged before each field is retained (finding: complete
        // Darwin serialization budgets).
        let aggregate = Cell::new(0usize);
        let charge = |additional: usize| -> Result<(), BindingError> {
            let total = aggregate.get().saturating_add(additional);
            aggregate.set(total);
            if total > vaeljs_std::darwin::plist::MAX_PLIST_BYTES {
                return Err(BindingError::coded(
                    DarwinErrorCode::LimitExceeded.as_str(),
                    "launchd plist aggregate bytes exceed limit",
                ));
            }
            Ok(())
        };

        parse_options_v8(
            scope,
            val,
            false,
            "spec must be a plain object",
            &[
                "label",
                "programArguments",
                "workingDirectory",
                "environmentVariables",
                "runAtLoad",
                "keepAlive",
                "standardOutPath",
                "standardErrorPath",
                "userName",
                "groupName",
            ],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "label" => {
                        let s = read_darwin_str(
                            scope,
                            v,
                            "label must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        charge(s.len())?;
                        label = Some(s);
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
                            let arg = read_darwin_str(
                                scope,
                                elem,
                                "programArguments elements must be strings",
                                MAX_STRING_ARG_BYTES,
                            )?;
                            charge(arg.len())?;
                            out.push(arg);
                        }
                        program_arguments = Some(out);
                    }
                    "workingDirectory" => {
                        let s = read_darwin_str(
                            scope,
                            v,
                            "workingDirectory must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        charge(s.len())?;
                        working_directory = Some(s);
                    }
                    "environmentVariables" => {
                        // Env-var keys are checked against the LIVE
                        // remaining launchd aggregate budget
                        // (recomputed per key) BEFORE conversion to
                        // Rust strings, and each key is charged
                        // BEFORE its value is read.
                        parse_options_v8_with_key_limit(
                            scope,
                            v,
                            false,
                            "environmentVariables must be a plain object",
                            || {
                                vaeljs_std::darwin::plist::MAX_PLIST_BYTES
                                    .saturating_sub(aggregate.get())
                            },
                            DarwinErrorCode::LimitExceeded.as_str(),
                            |scope, ek, ev| {
                                if ev.is_undefined() {
                                    return Ok(());
                                }
                                charge(ek.len())?;
                                let val_str = read_darwin_str(
                                    scope,
                                    ev,
                                    "environmentVariables values must be strings",
                                    MAX_STRING_ARG_BYTES,
                                )?;
                                charge(val_str.len())?;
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
                        let s = read_darwin_str(
                            scope,
                            v,
                            "standardOutPath must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        charge(s.len())?;
                        standard_out_path = Some(s);
                    }
                    "standardErrorPath" => {
                        let s = read_darwin_str(
                            scope,
                            v,
                            "standardErrorPath must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        charge(s.len())?;
                        standard_error_path = Some(s);
                    }
                    "userName" => {
                        let s = read_darwin_str(
                            scope,
                            v,
                            "userName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        charge(s.len())?;
                        user_name = Some(s);
                    }
                    "groupName" => {
                        let s = read_darwin_str(
                            scope,
                            v,
                            "groupName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        charge(s.len())?;
                        group_name = Some(s);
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

struct BytesPayload(Vec<u8>);
impl ToV8Payload for BytesPayload {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        bytes_to_v8(scope, self.0)
    }
}

impl ToV8Payload for Vec<KeychainItem> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let mut elems: Vec<v8::Local<'a, v8::Value>> = Vec::with_capacity(self.len());
        for item in self {
            let obj = null_obj(scope);
            set_str_checked(scope, obj, "service", &item.service)?;
            set_str_checked(scope, obj, "account", &item.account)?;
            set_opt_str_checked(scope, obj, "label", item.label.as_deref())?;
            set_opt_str_checked(scope, obj, "comment", item.comment.as_deref())?;
            set_opt_str_checked(scope, obj, "accessGroup", item.access_group.as_deref())?;
            elems.push(freeze_val(scope, obj));
        }
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
            return Err(BindingError::coded(
                DarwinErrorCode::System.as_str(),
                "failed to freeze array",
            ));
        }
        Ok(arr.into())
    }
}

impl ToV8Payload for Vec<LaunchdJob> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let mut elems: Vec<v8::Local<'a, v8::Value>> = Vec::with_capacity(self.len());
        for job in self {
            let obj = null_obj(scope);
            match job.pid {
                Some(p) => set_u64_num_checked(scope, obj, "pid", u64::from(p))?,
                None => set_prop_checked(scope, obj, "pid", v8::null(scope).into())?,
            }
            set_i64_num_checked(scope, obj, "status", i64::from(job.status))?;
            set_str_checked(scope, obj, "label", &job.label)?;
            elems.push(freeze_val(scope, obj));
        }
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
            return Err(BindingError::coded(
                DarwinErrorCode::System.as_str(),
                "failed to freeze array",
            ));
        }
        Ok(arr.into())
    }
}

impl ToV8Payload for LaunchdStatus {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let obj = null_obj(scope);
        set_str_checked(scope, obj, "label", &self.label)?;
        set_str_checked(scope, obj, "state", &self.state)?;
        match self.pid {
            Some(p) => set_u64_num_checked(scope, obj, "pid", u64::from(p))?,
            None => set_prop_checked(scope, obj, "pid", v8::null(scope).into())?,
        }
        set_opt_i64_num_checked(
            scope,
            obj,
            "lastExitCode",
            self.last_exit_code.map(i64::from),
        )?;
        set_opt_str_checked(scope, obj, "program", self.program.as_deref())?;
        set_opt_str_checked(scope, obj, "path", self.path.as_deref())?;
        let props = freeze_str_map_checked(scope, &self.properties)?;
        set_prop_checked(scope, obj, "properties", props)?;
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] account: JsInput<DarwinStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] account: JsInput<DarwinStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] account: JsInput<DarwinStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] account: JsInput<DarwinStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] account: JsInput<DarwinStrArg>,
    #[scoped] secret: JsInput<DarwinSecretBytesArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<()> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let sec = match secret.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinSecretBytesArg(b)) => b,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] account: JsInput<DarwinStrArg>,
    #[scoped] secret: JsInput<DarwinSecretBytesArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<()> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let sec = match secret.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinSecretBytesArg(b)) => b,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] account: JsInput<DarwinStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<bool> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] account: JsInput<DarwinStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<bool> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinOptStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Vec<KeychainItem>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinOptStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinOptStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Vec<KeychainItem>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinOptStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Vec<String>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] service: JsInput<DarwinStrArg>,
    #[scoped] options: JsInput<KeychainOptsArg>,
) -> JsOutcome<Vec<String>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
    };
    JsOutcome::from_res(launchd::status(d, &l))
}

#[op2]
async fn op_vael_darwin_launchd_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
    };
    JsOutcome::from_res(launchd::bootout(d, &l))
}

#[op2]
async fn op_vael_darwin_launchd_bootout(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        launchd::bootout(d, &l)
    })
    .await
}

#[op2]
fn op_vael_darwin_launchd_kickstart_sync(
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
    };
    JsOutcome::from_res(launchd::enable(d, &l))
}

#[op2]
async fn op_vael_darwin_launchd_enable(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
    };
    run_blocking(state, DarwinErrorCode::System.as_str(), move || {
        launchd::enable(d, &l)
    })
    .await
}

#[op2]
fn op_vael_darwin_launchd_disable_sync(
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
    };
    JsOutcome::from_res(launchd::disable(d, &l))
}

#[op2]
async fn op_vael_darwin_launchd_disable(
    state: Rc<RefCell<OpState>>,
    #[scoped] domain: JsInput<DomainArg>,
    #[scoped] label: JsInput<DarwinStrArg>,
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
        Ok(DarwinStrArg(s)) => s,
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
    #[scoped] text: JsInput<DarwinStrArg>,
) -> JsOutcome<Vec<LaunchdJob>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(DarwinStrArg(t)) => JsOutcome(Ok(launchd::parse_launchctl_list(&t))),
    }
}

#[op2]
fn op_vael_darwin_launchd_parse_print(
    #[scoped] label: JsInput<DarwinStrArg>,
    #[scoped] text: JsInput<DarwinStrArg>,
) -> JsOutcome<LaunchdStatus> {
    let l = match label.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
    };
    let t = match text.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(DarwinStrArg(s)) => s,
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
