//! QuickJS native bindings for `vael:linux/libsecret`, `vael:linux/keyring`,
//! `vael:linux/mounts`, and `vael:linux/systemd`.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, TypedArray, Value, function::Rest,
    object::Property,
};
use vaeljs_std::linux::keyring::{self, KeyEntry, KeyringScope};
use vaeljs_std::linux::libsecret::{self, LookupOptions, SecretEntry, SecretOptions};
use vaeljs_std::linux::mounts::{self, MountInfo};
use vaeljs_std::linux::systemd::{self, Scope, SystemctlOptions, UnitStatus, UnitSummary};
use vaeljs_std::linux::{LinuxError, LinuxErrorCode};
use zeroize::Zeroizing;

use super::{
    MAX_STRING_ARG_BYTES, define_method, define_prop, freeze_obj, new_null_obj, read_int_range,
    read_opt_str_with_invalid_code, read_secret_bytes_with_invalid_code,
    read_strict_str_with_invalid_code, run_async_gated, set_opt_str, set_opt_u64, shield_then_obj,
    shield_then_value, str_map_to_frozen_obj, strings_to_frozen_array,
};
use crate::native::{
    catch_to_rejected_promise, freeze_native, parse_options_with_keys, resolved_promise,
    throw_coded_error,
};

pub(crate) const LIBSECRET_SPECIFIER: &str = "vael:linux/libsecret";
pub(crate) const LIBSECRET_EXPORTS: &[&str] = &[
    "isAvailable",
    "isAvailableAsync",
    "probe",
    "getSecret",
    "getSecretSync",
    "getSecretString",
    "getSecretStringSync",
    "saveSecret",
    "saveSecretSync",
    "removeSecret",
    "removeSecretSync",
    "listSecrets",
    "listSecretsSync",
    "listAccounts",
    "listAccountsSync",
];

pub(crate) const KEYRING_SPECIFIER: &str = "vael:linux/keyring";
pub(crate) const KEYRING_EXPORTS: &[&str] = &[
    "isAvailable",
    "getSecret",
    "getSecretSync",
    "getSecretString",
    "getSecretStringSync",
    "saveSecret",
    "saveSecretSync",
    "removeSecret",
    "removeSecretSync",
    "listKeys",
    "listKeysSync",
    "setKeyTimeout",
    "setKeyTimeoutSync",
];

pub(crate) const MOUNTS_SPECIFIER: &str = "vael:linux/mounts";
pub(crate) const MOUNTS_EXPORTS: &[&str] = &[
    "isAvailable",
    "list",
    "listSync",
    "findMount",
    "findMountSync",
    "parseMountinfo",
];

pub(crate) const SYSTEMD_SPECIFIER: &str = "vael:linux/systemd";
pub(crate) const SYSTEMD_EXPORTS: &[&str] = &[
    "isAvailable",
    "notify",
    "notifySync",
    "ready",
    "readySync",
    "reloading",
    "reloadingSync",
    "stopping",
    "stoppingSync",
    "notifyStatus",
    "notifyStatusSync",
    "notifyRaw",
    "notifyRawSync",
    "watchdog",
    "watchdogSync",
    "watchdogUsec",
    "list",
    "listSync",
    "unitStatus",
    "unitStatusSync",
    "isActive",
    "isActiveSync",
    "isEnabled",
    "isEnabledSync",
    "start",
    "startSync",
    "stop",
    "stopSync",
    "restart",
    "restartSync",
    "reload",
    "reloadSync",
    "enable",
    "enableSync",
    "disable",
    "disableSync",
    "daemonReload",
    "daemonReloadSync",
    "parseSystemctlShow",
    "parseSystemctlList",
];

fn throw_linux_err(ctx: &Ctx<'_>, err: &LinuxError) -> rquickjs::Error {
    throw_coded_error(ctx, None, err.code().as_str(), &err.to_string())
}

/// Enqueue-time deadline computed at JS invocation (BEFORE the
/// admission gate), mirroring V8 `call_deadline`: `None` uses the
/// operation default, `Some(0)` and over-ceiling values clamp to
/// the bounded 24-hour ceiling. Queueing counts against it.
fn linux_call_deadline(timeout_ms: Option<u64>, default_ms: u64) -> std::time::Instant {
    const CEILING_MS: u64 = 86_400_000;
    let ms = match timeout_ms {
        None => default_ms.min(CEILING_MS),
        Some(0) => CEILING_MS,
        Some(ms) => ms.min(CEILING_MS),
    };
    std::time::Instant::now() + std::time::Duration::from_millis(ms)
}

/// Rewrites `timeout_ms` to the REMAINING budget at execution
/// start. `Some(0)` (unbounded in std) passes through; an expired
/// budget is a `Timeout` error, never rewritten to `0`.
///
/// # Errors
///
/// Returns [`LinuxError::Timeout`] when `deadline` has passed.
fn apply_remaining_timeout(
    timeout_ms: &mut Option<u64>,
    deadline: std::time::Instant,
) -> std::result::Result<(), LinuxError> {
    if matches!(*timeout_ms, Some(0)) {
        return Ok(());
    }
    if std::time::Instant::now() >= deadline {
        return Err(LinuxError::Timeout(
            "timed out waiting for a Linux command slot",
        ));
    }
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    let remaining_ms = u64::try_from(remaining.as_micros().div_ceil(1000)).unwrap_or(u64::MAX);
    if remaining_ms == 0 {
        return Err(LinuxError::Timeout(
            "timed out waiting for a Linux command slot",
        ));
    }
    *timeout_ms = Some(remaining_ms);
    Ok(())
}

fn read_linux_str<'js>(ctx: &Ctx<'js>, val: &Value<'js>, type_msg: &str) -> Result<String> {
    // Unpaired surrogates are `VAEL_LINUX_INVALID_INPUT`, matching V8.
    read_strict_str_with_invalid_code(
        ctx,
        val,
        type_msg,
        MAX_STRING_ARG_BYTES,
        LinuxErrorCode::LimitExceeded.as_str(),
        LinuxErrorCode::InvalidInput.as_str(),
    )
}

fn parse_libsecret_opts<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<SecretOptions> {
    let mut opts = SecretOptions::default();
    parse_options_with_keys(
        ctx,
        val,
        "options must be a plain object",
        &["label", "collection", "timeoutMs"],
        |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "label" => opts.label = Some(read_linux_str(ctx, v, "label must be a string")?),
                "collection" => {
                    opts.collection = Some(read_linux_str(ctx, v, "collection must be a string")?)
                }
                "timeoutMs" => {
                    let n = read_int_range(
                        ctx,
                        v,
                        0,
                        9_007_199_254_740_991,
                        "timeoutMs must be a number",
                        "timeoutMs must be a non-negative integer",
                    )?;
                    opts.timeout_ms = Some(u64::try_from(n).unwrap_or(0));
                }
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        "unknown property in LibsecretOptions",
                    ));
                }
            }
            Ok(())
        },
    )?;
    Ok(opts)
}

fn parse_lookup_opts<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<LookupOptions> {
    let mut opts = LookupOptions::default();
    parse_options_with_keys(
        ctx,
        val,
        "options must be a plain object",
        &["collection", "timeoutMs"],
        |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "collection" => {
                    opts.collection = Some(read_linux_str(ctx, v, "collection must be a string")?)
                }
                "timeoutMs" => {
                    let n = read_int_range(
                        ctx,
                        v,
                        0,
                        9_007_199_254_740_991,
                        "timeoutMs must be a number",
                        "timeoutMs must be a non-negative integer",
                    )?;
                    opts.timeout_ms = Some(u64::try_from(n).unwrap_or(0));
                }
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        "unknown property in LibsecretLookupOptions",
                    ));
                }
            }
            Ok(())
        },
    )?;
    Ok(opts)
}

fn parse_systemd_opts<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<SystemctlOptions> {
    let mut opts = SystemctlOptions::default();
    parse_options_with_keys(
        ctx,
        val,
        "options must be a plain object",
        &["timeoutMs"],
        |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "timeoutMs" => {
                    let n = read_int_range(
                        ctx,
                        v,
                        0,
                        9_007_199_254_740_991,
                        "timeoutMs must be a number",
                        "timeoutMs must be a non-negative integer",
                    )?;
                    opts.timeout_ms = Some(u64::try_from(n).unwrap_or(0));
                }
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        "unknown property in SystemctlOptions",
                    ));
                }
            }
            Ok(())
        },
    )?;
    Ok(opts)
}

fn parse_keyring_scope<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<KeyringScope> {
    let s = read_strict_str_with_invalid_code(
        ctx,
        val,
        "scope must be a string",
        32,
        LinuxErrorCode::InvalidInput.as_str(),
        LinuxErrorCode::InvalidInput.as_str(),
    )?;
    match s.as_str() {
        "session" => Ok(KeyringScope::Session),
        "user" => Ok(KeyringScope::User),
        "process" => Ok(KeyringScope::Process),
        _ => Err(throw_linux_err(
            ctx,
            &LinuxError::InvalidInput("keyring scope must be 'session', 'user', or 'process'"),
        )),
    }
}

fn parse_systemd_scope<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Scope> {
    let s = read_strict_str_with_invalid_code(
        ctx,
        val,
        "scope must be a string",
        32,
        LinuxErrorCode::InvalidInput.as_str(),
        LinuxErrorCode::InvalidInput.as_str(),
    )?;
    match s.as_str() {
        "system" => Ok(Scope::System),
        "user" => Ok(Scope::User),
        _ => Err(throw_linux_err(
            ctx,
            &LinuxError::InvalidInput("systemd scope must be 'system' or 'user'"),
        )),
    }
}

fn opt_bytes_to_js<'js>(ctx: &Ctx<'js>, opt: Option<Zeroizing<Vec<u8>>>) -> Result<Value<'js>> {
    match opt {
        None => Ok(Value::new_null(ctx.clone())),
        Some(bytes) => {
            let val = TypedArray::<u8>::new_copy(ctx.clone(), &bytes)?.into_value();
            shield_then_value(ctx, &val)?;
            Ok(val)
        }
    }
}

fn opt_zstring_to_js<'js>(ctx: &Ctx<'js>, opt: Option<Zeroizing<String>>) -> Result<Value<'js>> {
    match opt {
        None => Ok(Value::new_null(ctx.clone())),
        Some(s) => Ok(rquickjs::String::from_str(ctx.clone(), &s)?.into_value()),
    }
}

fn secret_entries_to_js<'js>(ctx: &Ctx<'js>, entries: Vec<SecretEntry>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, e) in entries.into_iter().enumerate() {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "service", e.service.as_str())?;
        define_prop(&obj, "account", e.account.as_str())?;
        set_opt_str(ctx, &obj, "label", e.label.as_deref())?;
        set_opt_u64(ctx, &obj, "created", e.created)?;
        set_opt_u64(ctx, &obj, "modified", e.modified)?;
        let frozen = freeze_obj(ctx, obj)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(frozen)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

fn key_entries_to_js<'js>(ctx: &Ctx<'js>, entries: Vec<KeyEntry>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, k) in entries.into_iter().enumerate() {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "id", f64::from(k.id))?;
        define_prop(&obj, "keyType", k.key_type.as_str())?;
        define_prop(&obj, "uid", f64::from(k.uid))?;
        define_prop(&obj, "gid", f64::from(k.gid))?;
        define_prop(&obj, "permissions", f64::from(k.permissions))?;
        define_prop(&obj, "description", k.description.as_str())?;
        set_opt_str(ctx, &obj, "service", k.service.as_deref())?;
        set_opt_str(ctx, &obj, "account", k.account.as_deref())?;
        let frozen = freeze_obj(ctx, obj)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(frozen)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

fn mount_info_to_js<'js>(ctx: &Ctx<'js>, m: &MountInfo) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "mountId", m.mount_id as f64)?;
    define_prop(&obj, "parentId", m.parent_id as f64)?;
    define_prop(&obj, "major", f64::from(m.major))?;
    define_prop(&obj, "minor", f64::from(m.minor))?;
    define_prop(&obj, "root", m.root.as_str())?;
    define_prop(&obj, "mountPoint", m.mount_point.as_str())?;
    let opts = strings_to_frozen_array(ctx, &m.mount_options)?;
    define_prop(&obj, "mountOptions", opts)?;
    let opt_fields = strings_to_frozen_array(ctx, &m.optional_fields)?;
    define_prop(&obj, "optionalFields", opt_fields)?;
    define_prop(&obj, "fsType", m.fs_type.as_str())?;
    define_prop(&obj, "source", m.source.as_str())?;
    let super_opts = strings_to_frozen_array(ctx, &m.super_options)?;
    define_prop(&obj, "superOptions", super_opts)?;
    freeze_obj(ctx, obj)
}

fn mounts_to_js<'js>(ctx: &Ctx<'js>, list: Vec<MountInfo>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, m) in list.iter().enumerate() {
        let val = mount_info_to_js(ctx, m)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(val).writable().enumerable().configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

fn unit_summaries_to_js<'js>(ctx: &Ctx<'js>, list: Vec<UnitSummary>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, u) in list.into_iter().enumerate() {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "unit", u.unit.as_str())?;
        define_prop(&obj, "load", u.load.as_str())?;
        define_prop(&obj, "active", u.active.as_str())?;
        define_prop(&obj, "sub", u.sub.as_str())?;
        define_prop(&obj, "description", u.description.as_str())?;
        let frozen = freeze_obj(ctx, obj)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(frozen)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

fn unit_status_to_js<'js>(ctx: &Ctx<'js>, st: UnitStatus) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "id", st.id.as_str())?;
    define_prop(&obj, "loadState", st.load_state.as_str())?;
    define_prop(&obj, "activeState", st.active_state.as_str())?;
    define_prop(&obj, "subState", st.sub_state.as_str())?;
    set_opt_str(ctx, &obj, "unitFileState", st.unit_file_state.as_deref())?;
    define_prop(&obj, "description", st.description.as_str())?;
    set_opt_u64(ctx, &obj, "mainPid", st.main_pid.map(u64::from))?;
    set_opt_str(ctx, &obj, "result", st.result.as_deref())?;
    let props = str_map_to_frozen_obj(ctx, &st.properties)?;
    define_prop(&obj, "properties", props)?;
    freeze_obj(ctx, obj)
}

pub(crate) fn libsecret_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let is_avail = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            Ok(libsecret::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let probe = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "probe takes no arguments"));
            }
            Ok(libsecret::probe())
        },
    )?;
    define_method(&obj, "probe", probe, 0)?;

    let is_available_async = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if !args.0.is_empty() {
                    return Err(Exception::throw_type(
                        ctx,
                        "isAvailableAsync takes no arguments",
                    ));
                }
                let deadline = linux_call_deadline(None, libsecret::DEFAULT_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        // Thread the ENQUEUE-time absolute deadline
                        // into the probe: admission queueing already
                        // consumed part of the budget, so the live
                        // round-trip gets only what remains of that
                        // same instant — never a fresh 5-second
                        // timeout after admission.
                        Ok::<bool, LinuxError>(libsecret::probe_with_deadline(deadline))
                    },
                    |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                )
            })
        },
    )?;
    define_method(&obj, "isAvailableAsync", is_available_async, 0)?;

    let get_secret = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() < 2 || args.0.len() > 3 {
                    return Err(Exception::throw_type(
                        ctx,
                        "getSecret takes 2 or 3 arguments",
                    ));
                }
                let svc = read_linux_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_lookup_opts(ctx, args.0.get(2))?;
                let deadline = linux_call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        libsecret::get_secret_with_options(&svc, &acct, Some(&opts))
                    },
                    opt_bytes_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "getSecret", get_secret, 2)?;

    let get_secret_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() < 2 || args.0.len() > 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "getSecretSync takes 2 or 3 arguments",
                ));
            }
            let svc = read_linux_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_lookup_opts(&ctx, args.0.get(2))?;
            let res = libsecret::get_secret_with_options(&svc, &acct, Some(&opts))
                .map_err(|e| throw_linux_err(&ctx, &e))?;
            opt_bytes_to_js(&ctx, res)
        },
    )?;
    define_method(&obj, "getSecretSync", get_secret_sync, 2)?;

    let get_secret_string = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() < 2 || args.0.len() > 3 {
                    return Err(Exception::throw_type(
                        ctx,
                        "getSecretString takes 2 or 3 arguments",
                    ));
                }
                let svc = read_linux_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_lookup_opts(ctx, args.0.get(2))?;
                let deadline = linux_call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        libsecret::get_secret_string_with_options(&svc, &acct, Some(&opts))
                    },
                    opt_zstring_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "getSecretString", get_secret_string, 2)?;

    let get_secret_string_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() < 2 || args.0.len() > 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "getSecretStringSync takes 2 or 3 arguments",
                ));
            }
            let svc = read_linux_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_lookup_opts(&ctx, args.0.get(2))?;
            let res = libsecret::get_secret_string_with_options(&svc, &acct, Some(&opts))
                .map_err(|e| throw_linux_err(&ctx, &e))?;
            opt_zstring_to_js(&ctx, res)
        },
    )?;
    define_method(&obj, "getSecretStringSync", get_secret_string_sync, 2)?;

    let save_secret = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() < 3 || args.0.len() > 4 {
                    return Err(Exception::throw_type(
                        ctx,
                        "saveSecret takes 3 or 4 arguments",
                    ));
                }
                let svc = read_linux_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[1], "account must be a string")?;
                let sec = read_secret_bytes_with_invalid_code(
                    ctx,
                    &args.0[2],
                    LinuxErrorCode::LimitExceeded.as_str(),
                    LinuxErrorCode::InvalidInput.as_str(),
                )?;
                let opts = parse_libsecret_opts(ctx, args.0.get(3))?;
                let deadline = linux_call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        libsecret::save_secret(&svc, &acct, &sec, Some(&opts))
                    },
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "saveSecret", save_secret, 3)?;

    let save_secret_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() < 3 || args.0.len() > 4 {
                return Err(Exception::throw_type(
                    &ctx,
                    "saveSecretSync takes 3 or 4 arguments",
                ));
            }
            let svc = read_linux_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[1], "account must be a string")?;
            let sec = read_secret_bytes_with_invalid_code(
                &ctx,
                &args.0[2],
                LinuxErrorCode::LimitExceeded.as_str(),
                LinuxErrorCode::InvalidInput.as_str(),
            )?;
            let opts = parse_libsecret_opts(&ctx, args.0.get(3))?;
            libsecret::save_secret(&svc, &acct, &sec, Some(&opts))
                .map_err(|e| throw_linux_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "saveSecretSync", save_secret_sync, 3)?;

    let remove_secret = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() < 2 || args.0.len() > 3 {
                    return Err(Exception::throw_type(
                        ctx,
                        "removeSecret takes 2 or 3 arguments",
                    ));
                }
                let svc = read_linux_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_lookup_opts(ctx, args.0.get(2))?;
                let deadline = linux_call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        libsecret::remove_secret_with_options(&svc, &acct, Some(&opts))
                    },
                    |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                )
            })
        },
    )?;
    define_method(&obj, "removeSecret", remove_secret, 2)?;

    let remove_secret_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if args.0.len() < 2 || args.0.len() > 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "removeSecretSync takes 2 or 3 arguments",
                ));
            }
            let svc = read_linux_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_lookup_opts(&ctx, args.0.get(2))?;
            libsecret::remove_secret_with_options(&svc, &acct, Some(&opts))
                .map_err(|e| throw_linux_err(&ctx, &e))
        },
    )?;
    define_method(&obj, "removeSecretSync", remove_secret_sync, 2)?;

    let list_secrets = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() > 2 {
                    return Err(Exception::throw_type(
                        ctx,
                        "listSecrets takes at most 2 arguments",
                    ));
                }
                let svc = read_opt_str_with_invalid_code(
                    ctx,
                    args.0.first(),
                    "service must be a string",
                    MAX_STRING_ARG_BYTES,
                    LinuxErrorCode::LimitExceeded.as_str(),
                    LinuxErrorCode::InvalidInput.as_str(),
                )?;
                let opts = parse_lookup_opts(ctx, args.0.get(1))?;
                let deadline = linux_call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        libsecret::list_secrets_with_options(svc.as_deref(), Some(&opts))
                    },
                    secret_entries_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "listSecrets", list_secrets, 0)?;

    let list_secrets_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() > 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "listSecretsSync takes at most 2 arguments",
                ));
            }
            let svc = read_opt_str_with_invalid_code(
                &ctx,
                args.0.first(),
                "service must be a string",
                MAX_STRING_ARG_BYTES,
                LinuxErrorCode::LimitExceeded.as_str(),
                LinuxErrorCode::InvalidInput.as_str(),
            )?;
            let opts = parse_lookup_opts(&ctx, args.0.get(1))?;
            let entries = libsecret::list_secrets_with_options(svc.as_deref(), Some(&opts))
                .map_err(|e| throw_linux_err(&ctx, &e))?;
            secret_entries_to_js(&ctx, entries)
        },
    )?;
    define_method(&obj, "listSecretsSync", list_secrets_sync, 0)?;

    let list_accounts = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.is_empty() || args.0.len() > 2 {
                    return Err(Exception::throw_type(
                        ctx,
                        "listAccounts takes 1 or 2 arguments",
                    ));
                }
                let svc = read_linux_str(ctx, &args.0[0], "service must be a string")?;
                let opts = parse_lookup_opts(ctx, args.0.get(1))?;
                let deadline = linux_call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        libsecret::list_accounts_with_options(&svc, Some(&opts))
                    },
                    |ctx, items| strings_to_frozen_array(ctx, &items),
                )
            })
        },
    )?;
    define_method(&obj, "listAccounts", list_accounts, 1)?;

    let list_accounts_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.is_empty() || args.0.len() > 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "listAccountsSync takes 1 or 2 arguments",
                ));
            }
            let svc = read_linux_str(&ctx, &args.0[0], "service must be a string")?;
            let opts = parse_lookup_opts(&ctx, args.0.get(1))?;
            let items = libsecret::list_accounts_with_options(&svc, Some(&opts))
                .map_err(|e| throw_linux_err(&ctx, &e))?;
            strings_to_frozen_array(&ctx, &items)
        },
    )?;
    define_method(&obj, "listAccountsSync", list_accounts_sync, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn keyring_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let is_avail = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            Ok(keyring::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let get_secret = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 3 {
                    return Err(Exception::throw_type(ctx, "getSecret takes 3 arguments"));
                }
                let sc = parse_keyring_scope(ctx, &args.0[0])?;
                let svc = read_linux_str(ctx, &args.0[1], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[2], "account must be a string")?;
                // Process-scope keys live on THIS thread's kernel
                // credentials: execute synchronously here (microsecond
                // syscalls) so async and sync process-scope calls
                // share the exact same process keyring.
                if sc == KeyringScope::Process {
                    let res = keyring::get_secret(sc, &svc, &acct)
                        .map_err(|e| throw_linux_err(ctx, &e))?;
                    return resolved_promise(ctx, opt_bytes_to_js(ctx, res)?);
                }
                let deadline = linux_call_deadline(None, 30_000);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |_deadline| keyring::get_secret(sc, &svc, &acct),
                    opt_bytes_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "getSecret", get_secret, 3)?;

    let get_secret_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "getSecretSync takes 3 arguments",
                ));
            }
            let sc = parse_keyring_scope(&ctx, &args.0[0])?;
            let svc = read_linux_str(&ctx, &args.0[1], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[2], "account must be a string")?;
            let res =
                keyring::get_secret(sc, &svc, &acct).map_err(|e| throw_linux_err(&ctx, &e))?;
            opt_bytes_to_js(&ctx, res)
        },
    )?;
    define_method(&obj, "getSecretSync", get_secret_sync, 3)?;

    let get_secret_string = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 3 {
                    return Err(Exception::throw_type(
                        ctx,
                        "getSecretString takes 3 arguments",
                    ));
                }
                let sc = parse_keyring_scope(ctx, &args.0[0])?;
                let svc = read_linux_str(ctx, &args.0[1], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[2], "account must be a string")?;
                if sc == KeyringScope::Process {
                    let res = keyring::get_secret_string(sc, &svc, &acct)
                        .map_err(|e| throw_linux_err(ctx, &e))?;
                    return resolved_promise(ctx, opt_zstring_to_js(ctx, res)?);
                }
                let deadline = linux_call_deadline(None, 30_000);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |_deadline| keyring::get_secret_string(sc, &svc, &acct),
                    opt_zstring_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "getSecretString", get_secret_string, 3)?;

    let get_secret_string_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "getSecretStringSync takes 3 arguments",
                ));
            }
            let sc = parse_keyring_scope(&ctx, &args.0[0])?;
            let svc = read_linux_str(&ctx, &args.0[1], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[2], "account must be a string")?;
            let res = keyring::get_secret_string(sc, &svc, &acct)
                .map_err(|e| throw_linux_err(&ctx, &e))?;
            opt_zstring_to_js(&ctx, res)
        },
    )?;
    define_method(&obj, "getSecretStringSync", get_secret_string_sync, 3)?;

    let save_secret = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 4 {
                    return Err(Exception::throw_type(ctx, "saveSecret takes 4 arguments"));
                }
                let sc = parse_keyring_scope(ctx, &args.0[0])?;
                let svc = read_linux_str(ctx, &args.0[1], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[2], "account must be a string")?;
                let sec = read_secret_bytes_with_invalid_code(
                    ctx,
                    &args.0[3],
                    LinuxErrorCode::LimitExceeded.as_str(),
                    LinuxErrorCode::InvalidInput.as_str(),
                )?;
                if sc == KeyringScope::Process {
                    keyring::save_secret(sc, &svc, &acct, &sec)
                        .map_err(|e| throw_linux_err(ctx, &e))?;
                    return resolved_promise(ctx, Value::new_undefined(ctx.clone()));
                }
                let deadline = linux_call_deadline(None, 30_000);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |_deadline| keyring::save_secret(sc, &svc, &acct, &sec),
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "saveSecret", save_secret, 4)?;

    let save_secret_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 4 {
                return Err(Exception::throw_type(
                    &ctx,
                    "saveSecretSync takes 4 arguments",
                ));
            }
            let sc = parse_keyring_scope(&ctx, &args.0[0])?;
            let svc = read_linux_str(&ctx, &args.0[1], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[2], "account must be a string")?;
            let sec = read_secret_bytes_with_invalid_code(
                &ctx,
                &args.0[3],
                LinuxErrorCode::LimitExceeded.as_str(),
                LinuxErrorCode::InvalidInput.as_str(),
            )?;
            keyring::save_secret(sc, &svc, &acct, &sec).map_err(|e| throw_linux_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "saveSecretSync", save_secret_sync, 4)?;

    let remove_secret = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 3 {
                    return Err(Exception::throw_type(ctx, "removeSecret takes 3 arguments"));
                }
                let sc = parse_keyring_scope(ctx, &args.0[0])?;
                let svc = read_linux_str(ctx, &args.0[1], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[2], "account must be a string")?;
                if sc == KeyringScope::Process {
                    let res = keyring::remove_secret(sc, &svc, &acct)
                        .map_err(|e| throw_linux_err(ctx, &e))?;
                    return resolved_promise(ctx, Value::new_bool(ctx.clone(), res));
                }
                let deadline = linux_call_deadline(None, 30_000);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |_deadline| keyring::remove_secret(sc, &svc, &acct),
                    |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                )
            })
        },
    )?;
    define_method(&obj, "removeSecret", remove_secret, 3)?;

    let remove_secret_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if args.0.len() != 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "removeSecretSync takes 3 arguments",
                ));
            }
            let sc = parse_keyring_scope(&ctx, &args.0[0])?;
            let svc = read_linux_str(&ctx, &args.0[1], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[2], "account must be a string")?;
            keyring::remove_secret(sc, &svc, &acct).map_err(|e| throw_linux_err(&ctx, &e))
        },
    )?;
    define_method(&obj, "removeSecretSync", remove_secret_sync, 3)?;

    let list_keys = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "listKeys takes 1 argument"));
                }
                let sc = parse_keyring_scope(ctx, &args.0[0])?;
                if sc == KeyringScope::Process {
                    let keys = keyring::list_keys(sc).map_err(|e| throw_linux_err(ctx, &e))?;
                    return resolved_promise(ctx, key_entries_to_js(ctx, keys)?);
                }
                let deadline = linux_call_deadline(None, 30_000);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |_deadline| keyring::list_keys(sc),
                    key_entries_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "listKeys", list_keys, 1)?;

    let list_keys_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "listKeysSync takes 1 argument"));
            }
            let sc = parse_keyring_scope(&ctx, &args.0[0])?;
            let keys = keyring::list_keys(sc).map_err(|e| throw_linux_err(&ctx, &e))?;
            key_entries_to_js(&ctx, keys)
        },
    )?;
    define_method(&obj, "listKeysSync", list_keys_sync, 1)?;

    let set_key_timeout = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 4 {
                    return Err(Exception::throw_type(
                        ctx,
                        "setKeyTimeout takes 4 arguments",
                    ));
                }
                let sc = parse_keyring_scope(ctx, &args.0[0])?;
                let svc = read_linux_str(ctx, &args.0[1], "service must be a string")?;
                let acct = read_linux_str(ctx, &args.0[2], "account must be a string")?;
                let secs = read_int_range(
                    ctx,
                    &args.0[3],
                    0,
                    i64::from(u32::MAX),
                    "timeoutSeconds must be a number",
                    "timeoutSeconds must be a non-negative 32-bit integer",
                )? as u32;
                if sc == KeyringScope::Process {
                    keyring::set_timeout(sc, &svc, &acct, secs)
                        .map_err(|e| throw_linux_err(ctx, &e))?;
                    return resolved_promise(ctx, Value::new_undefined(ctx.clone()));
                }
                let deadline = linux_call_deadline(None, 30_000);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |_deadline| keyring::set_timeout(sc, &svc, &acct, secs),
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "setKeyTimeout", set_key_timeout, 4)?;

    let set_key_timeout_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 4 {
                return Err(Exception::throw_type(
                    &ctx,
                    "setKeyTimeoutSync takes 4 arguments",
                ));
            }
            let sc = parse_keyring_scope(&ctx, &args.0[0])?;
            let svc = read_linux_str(&ctx, &args.0[1], "service must be a string")?;
            let acct = read_linux_str(&ctx, &args.0[2], "account must be a string")?;
            let secs = read_int_range(
                &ctx,
                &args.0[3],
                0,
                i64::from(u32::MAX),
                "timeoutSeconds must be a number",
                "timeoutSeconds must be a non-negative 32-bit integer",
            )? as u32;
            keyring::set_timeout(sc, &svc, &acct, secs).map_err(|e| throw_linux_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "setKeyTimeoutSync", set_key_timeout_sync, 4)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn mounts_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let is_avail = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            Ok(mounts::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if !args.0.is_empty() {
                    return Err(Exception::throw_type(ctx, "list takes no arguments"));
                }
                let deadline = linux_call_deadline(None, 30_000);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |_deadline| mounts::list(),
                    mounts_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "list", list, 0)?;

    let list_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "listSync takes no arguments"));
            }
            let entries = mounts::list().map_err(|e| throw_linux_err(&ctx, &e))?;
            mounts_to_js(&ctx, entries)
        },
    )?;
    define_method(&obj, "listSync", list_sync, 0)?;

    let find_mount = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "findMount takes 1 argument"));
                }
                let p = read_linux_str(ctx, &args.0[0], "path must be a string")?;
                let pb = PathBuf::from(p);
                let deadline = linux_call_deadline(None, 30_000);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |_deadline| mounts::find_mount(&pb),
                    |ctx, opt| match opt {
                        Some(m) => mount_info_to_js(ctx, &m),
                        None => Ok(Value::new_null(ctx.clone())),
                    },
                )
            })
        },
    )?;
    define_method(&obj, "findMount", find_mount, 1)?;

    let find_mount_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "findMountSync takes 1 argument",
                ));
            }
            let p = read_linux_str(&ctx, &args.0[0], "path must be a string")?;
            let opt =
                mounts::find_mount(&PathBuf::from(p)).map_err(|e| throw_linux_err(&ctx, &e))?;
            match opt {
                Some(m) => mount_info_to_js(&ctx, &m),
                None => Ok(Value::new_null(ctx)),
            }
        },
    )?;
    define_method(&obj, "findMountSync", find_mount_sync, 1)?;

    let parse_mountinfo = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseMountinfo takes 1 argument",
                ));
            }
            let text = read_strict_str_with_invalid_code(
                &ctx,
                &args.0[0],
                "text must be a string",
                mounts::MAX_MOUNTINFO_BYTES,
                LinuxErrorCode::LimitExceeded.as_str(),
                LinuxErrorCode::InvalidInput.as_str(),
            )?;
            let entries = mounts::parse_mountinfo(&text).map_err(|e| throw_linux_err(&ctx, &e))?;
            mounts_to_js(&ctx, entries)
        },
    )?;
    define_method(&obj, "parseMountinfo", parse_mountinfo, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn systemd_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let is_avail = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            Ok(systemd::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    macro_rules! sd0 {
        ($async_name:literal, $sync_name:literal, $rust_fn:path) => {{
            let fa = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if !args.0.is_empty() {
                            return Err(Exception::throw_type(
                                ctx,
                                concat!($async_name, " takes no arguments"),
                            ));
                        }
                        let deadline =
                            linux_call_deadline(None, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
                        run_async_gated(
                            ctx,
                            LinuxErrorCode::System.as_str(),
                            LinuxErrorCode::Timeout.as_str(),
                            LinuxErrorCode::LimitExceeded.as_str(),
                            deadline,
                            move |_deadline| $rust_fn(),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 0)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
                    if !args.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes no arguments"),
                        ));
                    }
                    $rust_fn().map_err(|e| throw_linux_err(&ctx, &e))
                },
            )?;
            define_method(&obj, $sync_name, fs, 0)?;
        }};
    }

    macro_rules! sd1_str_bool {
        ($async_name:literal, $sync_name:literal, $rust_fn:path) => {{
            let fa = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if args.0.len() != 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                concat!($async_name, " takes 1 argument"),
                            ));
                        }
                        let msg = read_linux_str(ctx, &args.0[0], "argument must be a string")?;
                        let deadline =
                            linux_call_deadline(None, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
                        run_async_gated(
                            ctx,
                            LinuxErrorCode::System.as_str(),
                            LinuxErrorCode::Timeout.as_str(),
                            LinuxErrorCode::LimitExceeded.as_str(),
                            deadline,
                            move |_deadline| $rust_fn(&msg),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 1)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
                    if args.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes 1 argument"),
                        ));
                    }
                    let msg = read_linux_str(&ctx, &args.0[0], "argument must be a string")?;
                    $rust_fn(&msg).map_err(|e| throw_linux_err(&ctx, &e))
                },
            )?;
            define_method(&obj, $sync_name, fs, 1)?;
        }};
    }

    sd1_str_bool!("notify", "notifySync", systemd::notify);
    sd0!("ready", "readySync", systemd::ready);
    sd0!("reloading", "reloadingSync", systemd::reloading);
    sd0!("stopping", "stoppingSync", systemd::stopping);
    sd1_str_bool!("notifyStatus", "notifyStatusSync", systemd::notify_status);
    sd1_str_bool!("notifyRaw", "notifyRawSync", systemd::notify_raw);
    sd0!("watchdog", "watchdogSync", systemd::watchdog);

    let watchdog_usec = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "watchdogUsec takes no arguments",
                ));
            }
            let v = systemd::watchdog_usec().map_err(|e| throw_linux_err(&ctx, &e))?;
            match v {
                Some(n) => Ok(Value::new_float(ctx, n as f64)),
                None => Ok(Value::new_null(ctx)),
            }
        },
    )?;
    define_method(&obj, "watchdogUsec", watchdog_usec, 0)?;

    let list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.is_empty() || args.0.len() > 2 {
                    return Err(Exception::throw_type(ctx, "list takes 1 or 2 arguments"));
                }
                let sc = parse_systemd_scope(ctx, &args.0[0])?;
                let opts = parse_systemd_opts(ctx, args.0.get(1))?;
                let deadline =
                    linux_call_deadline(opts.timeout_ms, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        systemd::list_with_options(sc, opts)
                    },
                    unit_summaries_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "list", list, 1)?;

    let list_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.is_empty() || args.0.len() > 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "listSync takes 1 or 2 arguments",
                ));
            }
            let sc = parse_systemd_scope(&ctx, &args.0[0])?;
            let opts = parse_systemd_opts(&ctx, args.0.get(1))?;
            let units =
                systemd::list_with_options(sc, opts).map_err(|e| throw_linux_err(&ctx, &e))?;
            unit_summaries_to_js(&ctx, units)
        },
    )?;
    define_method(&obj, "listSync", list_sync, 1)?;

    let unit_status = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() < 2 || args.0.len() > 3 {
                    return Err(Exception::throw_type(
                        ctx,
                        "unitStatus takes 2 or 3 arguments",
                    ));
                }
                let sc = parse_systemd_scope(ctx, &args.0[0])?;
                let unit = read_linux_str(ctx, &args.0[1], "unit must be a string")?;
                let opts = parse_systemd_opts(ctx, args.0.get(2))?;
                let deadline =
                    linux_call_deadline(opts.timeout_ms, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        systemd::status_with_options(sc, &unit, opts)
                    },
                    unit_status_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "unitStatus", unit_status, 2)?;

    let unit_status_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() < 2 || args.0.len() > 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "unitStatusSync takes 2 or 3 arguments",
                ));
            }
            let sc = parse_systemd_scope(&ctx, &args.0[0])?;
            let unit = read_linux_str(&ctx, &args.0[1], "unit must be a string")?;
            let opts = parse_systemd_opts(&ctx, args.0.get(2))?;
            let st = systemd::status_with_options(sc, &unit, opts)
                .map_err(|e| throw_linux_err(&ctx, &e))?;
            unit_status_to_js(&ctx, st)
        },
    )?;
    define_method(&obj, "unitStatusSync", unit_status_sync, 2)?;

    macro_rules! unit_bool_fn {
        ($async_name:literal, $sync_name:literal, $rust_fn:path) => {{
            let fa = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if args.0.len() < 2 || args.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                concat!($async_name, " takes 2 or 3 arguments"),
                            ));
                        }
                        let sc = parse_systemd_scope(ctx, &args.0[0])?;
                        let unit = read_linux_str(ctx, &args.0[1], "unit must be a string")?;
                        let opts = parse_systemd_opts(ctx, args.0.get(2))?;
                        let deadline = linux_call_deadline(
                            opts.timeout_ms,
                            systemd::DEFAULT_COMMAND_TIMEOUT_MS,
                        );
                        run_async_gated(
                            ctx,
                            LinuxErrorCode::System.as_str(),
                            LinuxErrorCode::Timeout.as_str(),
                            LinuxErrorCode::LimitExceeded.as_str(),
                            deadline,
                            move |deadline| {
                                let mut opts = opts;
                                apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                                $rust_fn(sc, &unit, opts)
                            },
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 2)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
                    if args.0.len() < 2 || args.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes 2 or 3 arguments"),
                        ));
                    }
                    let sc = parse_systemd_scope(&ctx, &args.0[0])?;
                    let unit = read_linux_str(&ctx, &args.0[1], "unit must be a string")?;
                    let opts = parse_systemd_opts(&ctx, args.0.get(2))?;
                    $rust_fn(sc, &unit, opts).map_err(|e| throw_linux_err(&ctx, &e))
                },
            )?;
            define_method(&obj, $sync_name, fs, 2)?;
        }};
    }

    macro_rules! unit_void_fn {
        ($async_name:literal, $sync_name:literal, $rust_fn:path) => {{
            let fa = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if args.0.len() < 2 || args.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                concat!($async_name, " takes 2 or 3 arguments"),
                            ));
                        }
                        let sc = parse_systemd_scope(ctx, &args.0[0])?;
                        let unit = read_linux_str(ctx, &args.0[1], "unit must be a string")?;
                        let opts = parse_systemd_opts(ctx, args.0.get(2))?;
                        let deadline = linux_call_deadline(
                            opts.timeout_ms,
                            systemd::DEFAULT_COMMAND_TIMEOUT_MS,
                        );
                        run_async_gated(
                            ctx,
                            LinuxErrorCode::System.as_str(),
                            LinuxErrorCode::Timeout.as_str(),
                            LinuxErrorCode::LimitExceeded.as_str(),
                            deadline,
                            move |deadline| {
                                let mut opts = opts;
                                apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                                $rust_fn(sc, &unit, opts)
                            },
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 2)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if args.0.len() < 2 || args.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes 2 or 3 arguments"),
                        ));
                    }
                    let sc = parse_systemd_scope(&ctx, &args.0[0])?;
                    let unit = read_linux_str(&ctx, &args.0[1], "unit must be a string")?;
                    let opts = parse_systemd_opts(&ctx, args.0.get(2))?;
                    $rust_fn(sc, &unit, opts).map_err(|e| throw_linux_err(&ctx, &e))?;
                    Ok(Value::new_undefined(ctx))
                },
            )?;
            define_method(&obj, $sync_name, fs, 2)?;
        }};
    }

    unit_bool_fn!("isActive", "isActiveSync", systemd::is_active_with_options);
    unit_bool_fn!(
        "isEnabled",
        "isEnabledSync",
        systemd::is_enabled_with_options
    );
    unit_void_fn!("start", "startSync", systemd::start_with_options);
    unit_void_fn!("stop", "stopSync", systemd::stop_with_options);
    unit_void_fn!("restart", "restartSync", systemd::restart_with_options);
    unit_void_fn!("reload", "reloadSync", systemd::reload_with_options);
    unit_void_fn!("enable", "enableSync", systemd::enable_with_options);
    unit_void_fn!("disable", "disableSync", systemd::disable_with_options);

    let daemon_reload = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.is_empty() || args.0.len() > 2 {
                    return Err(Exception::throw_type(
                        ctx,
                        "daemonReload takes 1 or 2 arguments",
                    ));
                }
                let sc = parse_systemd_scope(ctx, &args.0[0])?;
                let opts = parse_systemd_opts(ctx, args.0.get(1))?;
                let deadline =
                    linux_call_deadline(opts.timeout_ms, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
                run_async_gated(
                    ctx,
                    LinuxErrorCode::System.as_str(),
                    LinuxErrorCode::Timeout.as_str(),
                    LinuxErrorCode::LimitExceeded.as_str(),
                    deadline,
                    move |deadline| {
                        let mut opts = opts;
                        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                        systemd::daemon_reload_with_options(sc, opts)
                    },
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "daemonReload", daemon_reload, 1)?;

    let daemon_reload_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.is_empty() || args.0.len() > 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "daemonReloadSync takes 1 or 2 arguments",
                ));
            }
            let sc = parse_systemd_scope(&ctx, &args.0[0])?;
            let opts = parse_systemd_opts(&ctx, args.0.get(1))?;
            systemd::daemon_reload_with_options(sc, opts).map_err(|e| throw_linux_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "daemonReloadSync", daemon_reload_sync, 1)?;

    let parse_show = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseSystemctlShow takes 1 argument",
                ));
            }
            let text = read_linux_str(&ctx, &args.0[0], "text must be a string")?;
            unit_status_to_js(&ctx, systemd::parse_systemctl_show(&text))
        },
    )?;
    define_method(&obj, "parseSystemctlShow", parse_show, 1)?;

    let parse_list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseSystemctlList takes 1 argument",
                ));
            }
            let text = read_linux_str(&ctx, &args.0[0], "text must be a string")?;
            unit_summaries_to_js(&ctx, systemd::parse_systemctl_list(&text))
        },
    )?;
    define_method(&obj, "parseSystemctlList", parse_list, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

super::platform_module_def!(
    LinuxLibsecretModule,
    LIBSECRET_SPECIFIER,
    LIBSECRET_EXPORTS,
    linux_libsecret
);
super::platform_module_def!(
    LinuxKeyringModule,
    KEYRING_SPECIFIER,
    KEYRING_EXPORTS,
    linux_keyring
);
super::platform_module_def!(
    LinuxMountsModule,
    MOUNTS_SPECIFIER,
    MOUNTS_EXPORTS,
    linux_mounts
);
super::platform_module_def!(
    LinuxSystemdModule,
    SYSTEMD_SPECIFIER,
    SYSTEMD_EXPORTS,
    linux_systemd
);
