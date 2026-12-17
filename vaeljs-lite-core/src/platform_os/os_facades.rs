//! QuickJS native bindings for cross-platform OS facades `vael:os/keyring`
//! and `vael:os/service`.

#![forbid(unsafe_code)]

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, TypedArray, Value, function::Rest,
    object::Property,
};
use vaeljs_std::os_facades::keyring::{
    self, KeyringBackend, KeyringEntry, KeyringError, KeyringErrorCode, KeyringOptions,
};
use vaeljs_std::os_facades::service::{
    self, ServiceError, ServiceErrorCode, ServiceInfo, ServiceScope, ServiceState,
};
use zeroize::Zeroizing;

use super::{
    MAX_STRING_ARG_BYTES, define_method, define_prop, freeze_obj, new_null_obj, read_opt_str,
    read_secret_bytes, read_strict_str, run_async, set_opt_str, set_opt_u64, shield_then_obj,
    shield_then_value, strings_to_frozen_array,
};
use crate::native::{
    catch_to_rejected_promise, freeze_native, parse_options_with_keys, throw_coded_error,
};

pub(crate) const KEYRING_SPECIFIER: &str = "vael:os/keyring";
pub(crate) const KEYRING_EXPORTS: &[&str] = &[
    "isAvailable",
    "isAvailableAsync",
    "wipeSecret",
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

pub(crate) const SERVICE_SPECIFIER: &str = "vael:os/service";
pub(crate) const SERVICE_EXPORTS: &[&str] = &[
    "isAvailable",
    "list",
    "listSync",
    "status",
    "statusSync",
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
];

fn throw_keyring_err(ctx: &Ctx<'_>, err: &KeyringError) -> rquickjs::Error {
    throw_coded_error(ctx, None, err.code().as_str(), &err.to_string())
}

fn throw_service_err(ctx: &Ctx<'_>, err: &ServiceError) -> rquickjs::Error {
    throw_coded_error(ctx, None, err.code().as_str(), &err.to_string())
}

fn read_keyring_str<'js>(ctx: &Ctx<'js>, val: &Value<'js>, type_msg: &str) -> Result<String> {
    read_strict_str(
        ctx,
        val,
        type_msg,
        MAX_STRING_ARG_BYTES,
        KeyringErrorCode::LimitExceeded.as_str(),
    )
}

fn read_service_str<'js>(ctx: &Ctx<'js>, val: &Value<'js>, type_msg: &str) -> Result<String> {
    read_strict_str(
        ctx,
        val,
        type_msg,
        MAX_STRING_ARG_BYTES,
        ServiceErrorCode::LimitExceeded.as_str(),
    )
}

fn parse_keyring_opts<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<KeyringOptions> {
    let mut opts = KeyringOptions::default();
    parse_options_with_keys(
        ctx,
        val,
        "options must be a plain object",
        &["backend", "label", "comment", "accessGroup"],
        |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "backend" => {
                    let b = read_strict_str(
                        ctx,
                        v,
                        "backend must be a string",
                        64,
                        KeyringErrorCode::InvalidInput.as_str(),
                    )?;
                    opts.backend = match b.as_str() {
                        "auto" => KeyringBackend::Auto,
                        "libsecret" => KeyringBackend::Libsecret,
                        "linux-kernel" => KeyringBackend::LinuxKernel,
                        "darwin-keychain" => KeyringBackend::DarwinKeychain,
                        "win32-cred" => KeyringBackend::Win32Cred,
                        _ => {
                            return Err(throw_keyring_err(
                                ctx,
                                &KeyringError::InvalidInput("unknown keyring backend"),
                            ));
                        }
                    };
                }
                "label" => opts.label = Some(read_keyring_str(ctx, v, "label must be a string")?),
                "comment" => {
                    opts.comment = Some(read_keyring_str(ctx, v, "comment must be a string")?)
                }
                "accessGroup" => {
                    opts.access_group =
                        Some(read_keyring_str(ctx, v, "accessGroup must be a string")?)
                }
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        "unknown property in KeyringOptions",
                    ));
                }
            }
            Ok(())
        },
    )?;
    Ok(opts)
}

fn parse_service_scope<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<ServiceScope> {
    let s = read_strict_str(
        ctx,
        val,
        "scope must be a string",
        32,
        ServiceErrorCode::InvalidInput.as_str(),
    )?;
    match s.as_str() {
        "system" => Ok(ServiceScope::System),
        "user" => Ok(ServiceScope::User),
        _ => Err(throw_service_err(
            ctx,
            &ServiceError::InvalidInput("service scope must be 'system' or 'user'"),
        )),
    }
}

fn parse_opt_service_scope<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<ServiceScope> {
    match val {
        None => Ok(ServiceScope::System),
        Some(v) if v.is_undefined() => Ok(ServiceScope::System),
        Some(v) => parse_service_scope(ctx, v),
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

fn keyring_entries_to_js<'js>(ctx: &Ctx<'js>, entries: Vec<KeyringEntry>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, e) in entries.into_iter().enumerate() {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "service", e.service.as_str())?;
        define_prop(&obj, "account", e.account.as_str())?;
        set_opt_str(ctx, &obj, "label", e.label.as_deref())?;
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

fn service_state_str(st: ServiceState) -> &'static str {
    match st {
        ServiceState::Active => "active",
        ServiceState::Inactive => "inactive",
        ServiceState::Failed => "failed",
        ServiceState::Activating => "activating",
        ServiceState::Deactivating => "deactivating",
        ServiceState::Unknown => "unknown",
    }
}

fn service_info_to_js<'js>(ctx: &Ctx<'js>, info: &ServiceInfo) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "name", info.name.as_str())?;
    set_opt_str(ctx, &obj, "description", info.description.as_deref())?;
    define_prop(&obj, "state", service_state_str(info.state))?;
    match info.enabled {
        Some(b) => define_prop(&obj, "enabled", b)?,
        None => define_prop(&obj, "enabled", Value::new_null(ctx.clone()))?,
    }
    set_opt_u64(ctx, &obj, "pid", info.pid.map(u64::from))?;
    freeze_obj(ctx, obj)
}

fn services_to_js<'js>(ctx: &Ctx<'js>, items: Vec<ServiceInfo>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, info) in items.iter().enumerate() {
        let val = service_info_to_js(ctx, info)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(val).writable().enumerable().configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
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

    let is_avail_async = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if !args.0.is_empty() {
                    return Err(Exception::throw_type(
                        ctx,
                        "isAvailableAsync takes no arguments",
                    ));
                }
                run_async(
                    ctx,
                    KeyringErrorCode::System.as_str(),
                    || Ok::<bool, KeyringError>(keyring::is_available()),
                    |ctx, available| Ok(Value::new_bool(ctx.clone(), available)),
                )
            })
        },
    )?;
    define_method(&obj, "isAvailableAsync", is_avail_async, 0)?;

    let wipe_secret = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "wipeSecret takes exactly one argument",
                ));
            }
            crate::native::wipe_uint8_array_secret(&ctx, &args.0[0])?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "wipeSecret", wipe_secret, 1)?;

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
                let svc = read_keyring_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_keyring_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_keyring_opts(ctx, args.0.get(2))?;
                run_async(
                    ctx,
                    KeyringErrorCode::System.as_str(),
                    move || keyring::get_secret(&svc, &acct, Some(&opts)),
                    opt_bytes_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "getSecret", get_secret, 3)?;

    let get_secret_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() < 2 || args.0.len() > 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "getSecretSync takes 2 or 3 arguments",
                ));
            }
            let svc = read_keyring_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_keyring_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_keyring_opts(&ctx, args.0.get(2))?;
            let res = keyring::get_secret(&svc, &acct, Some(&opts))
                .map_err(|e| throw_keyring_err(&ctx, &e))?;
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
                let svc = read_keyring_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_keyring_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_keyring_opts(ctx, args.0.get(2))?;
                run_async(
                    ctx,
                    KeyringErrorCode::System.as_str(),
                    move || keyring::get_secret_string(&svc, &acct, Some(&opts)),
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
            let svc = read_keyring_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_keyring_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_keyring_opts(&ctx, args.0.get(2))?;
            let res = keyring::get_secret_string(&svc, &acct, Some(&opts))
                .map_err(|e| throw_keyring_err(&ctx, &e))?;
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
                let svc = read_keyring_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_keyring_str(ctx, &args.0[1], "account must be a string")?;
                let sec =
                    read_secret_bytes(ctx, &args.0[2], KeyringErrorCode::LimitExceeded.as_str())?;
                let opts = parse_keyring_opts(ctx, args.0.get(3))?;
                run_async(
                    ctx,
                    KeyringErrorCode::System.as_str(),
                    move || keyring::save_secret(&svc, &acct, &sec, Some(&opts)),
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "saveSecret", save_secret, 4)?;

    let save_secret_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() < 3 || args.0.len() > 4 {
                return Err(Exception::throw_type(
                    &ctx,
                    "saveSecretSync takes 3 or 4 arguments",
                ));
            }
            let svc = read_keyring_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_keyring_str(&ctx, &args.0[1], "account must be a string")?;
            let sec =
                read_secret_bytes(&ctx, &args.0[2], KeyringErrorCode::LimitExceeded.as_str())?;
            let opts = parse_keyring_opts(&ctx, args.0.get(3))?;
            keyring::save_secret(&svc, &acct, &sec, Some(&opts))
                .map_err(|e| throw_keyring_err(&ctx, &e))?;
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
                let svc = read_keyring_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_keyring_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_keyring_opts(ctx, args.0.get(2))?;
                run_async(
                    ctx,
                    KeyringErrorCode::System.as_str(),
                    move || keyring::remove_secret(&svc, &acct, Some(&opts)),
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
            let svc = read_keyring_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_keyring_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_keyring_opts(&ctx, args.0.get(2))?;
            keyring::remove_secret(&svc, &acct, Some(&opts))
                .map_err(|e| throw_keyring_err(&ctx, &e))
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
                let svc = read_opt_str(
                    ctx,
                    args.0.first(),
                    "service must be a string",
                    MAX_STRING_ARG_BYTES,
                    KeyringErrorCode::LimitExceeded.as_str(),
                )?;
                let opts = parse_keyring_opts(ctx, args.0.get(1))?;
                run_async(
                    ctx,
                    KeyringErrorCode::System.as_str(),
                    move || keyring::list_secrets(svc.as_deref(), Some(&opts)),
                    keyring_entries_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "listSecrets", list_secrets, 2)?;

    let list_secrets_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() > 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "listSecretsSync takes at most 2 arguments",
                ));
            }
            let svc = read_opt_str(
                &ctx,
                args.0.first(),
                "service must be a string",
                MAX_STRING_ARG_BYTES,
                KeyringErrorCode::LimitExceeded.as_str(),
            )?;
            let opts = parse_keyring_opts(&ctx, args.0.get(1))?;
            let entries = keyring::list_secrets(svc.as_deref(), Some(&opts))
                .map_err(|e| throw_keyring_err(&ctx, &e))?;
            keyring_entries_to_js(&ctx, entries)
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
                let svc = read_keyring_str(ctx, &args.0[0], "service must be a string")?;
                let opts = parse_keyring_opts(ctx, args.0.get(1))?;
                run_async(
                    ctx,
                    KeyringErrorCode::System.as_str(),
                    move || keyring::list_accounts(&svc, Some(&opts)),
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
            let svc = read_keyring_str(&ctx, &args.0[0], "service must be a string")?;
            let opts = parse_keyring_opts(&ctx, args.0.get(1))?;
            let items = keyring::list_accounts(&svc, Some(&opts))
                .map_err(|e| throw_keyring_err(&ctx, &e))?;
            strings_to_frozen_array(&ctx, &items)
        },
    )?;
    define_method(&obj, "listAccountsSync", list_accounts_sync, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn service_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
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
            Ok(service::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() > 1 {
                    return Err(Exception::throw_type(ctx, "list takes at most 1 argument"));
                }
                let sc = parse_opt_service_scope(ctx, args.0.first())?;
                run_async(
                    ctx,
                    ServiceErrorCode::System.as_str(),
                    move || service::list(sc),
                    services_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "list", list, 1)?;

    let list_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() > 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "listSync takes at most 1 argument",
                ));
            }
            let sc = parse_opt_service_scope(&ctx, args.0.first())?;
            let items = service::run_sync(move || service::list(sc))
                .map_err(|e| throw_service_err(&ctx, &e))?;
            services_to_js(&ctx, items)
        },
    )?;
    define_method(&obj, "listSync", list_sync, 0)?;

    let status = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 2 {
                    return Err(Exception::throw_type(ctx, "status takes 2 arguments"));
                }
                let sc = parse_service_scope(ctx, &args.0[0])?;
                let name = read_service_str(ctx, &args.0[1], "name must be a string")?;
                run_async(
                    ctx,
                    ServiceErrorCode::System.as_str(),
                    move || service::status(sc, &name),
                    |ctx, info| service_info_to_js(ctx, &info),
                )
            })
        },
    )?;
    define_method(&obj, "status", status, 2)?;

    let status_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 2 {
                return Err(Exception::throw_type(&ctx, "statusSync takes 2 arguments"));
            }
            let sc = parse_service_scope(&ctx, &args.0[0])?;
            let name = read_service_str(&ctx, &args.0[1], "name must be a string")?;
            let info = service::run_sync(move || service::status(sc, &name))
                .map_err(|e| throw_service_err(&ctx, &e))?;
            service_info_to_js(&ctx, &info)
        },
    )?;
    define_method(&obj, "statusSync", status_sync, 2)?;

    macro_rules! svc_bool2 {
        ($async_name:literal, $sync_name:literal, $rust_fn:path) => {{
            let fa = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if args.0.len() != 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                concat!($async_name, " takes 2 arguments"),
                            ));
                        }
                        let sc = parse_service_scope(ctx, &args.0[0])?;
                        let name = read_service_str(ctx, &args.0[1], "name must be a string")?;
                        run_async(
                            ctx,
                            ServiceErrorCode::System.as_str(),
                            move || $rust_fn(sc, &name),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 2)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
                    if args.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes 2 arguments"),
                        ));
                    }
                    let sc = parse_service_scope(&ctx, &args.0[0])?;
                    let name = read_service_str(&ctx, &args.0[1], "name must be a string")?;
                    service::run_sync(move || $rust_fn(sc, &name))
                        .map_err(|e| throw_service_err(&ctx, &e))
                },
            )?;
            define_method(&obj, $sync_name, fs, 2)?;
        }};
    }

    macro_rules! svc_void2 {
        ($async_name:literal, $sync_name:literal, $rust_fn:path) => {{
            let fa = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if args.0.len() != 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                concat!($async_name, " takes 2 arguments"),
                            ));
                        }
                        let sc = parse_service_scope(ctx, &args.0[0])?;
                        let name = read_service_str(ctx, &args.0[1], "name must be a string")?;
                        run_async(
                            ctx,
                            ServiceErrorCode::System.as_str(),
                            move || $rust_fn(sc, &name),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 2)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if args.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes 2 arguments"),
                        ));
                    }
                    let sc = parse_service_scope(&ctx, &args.0[0])?;
                    let name = read_service_str(&ctx, &args.0[1], "name must be a string")?;
                    service::run_sync(move || $rust_fn(sc, &name))
                        .map_err(|e| throw_service_err(&ctx, &e))?;
                    Ok(Value::new_undefined(ctx))
                },
            )?;
            define_method(&obj, $sync_name, fs, 2)?;
        }};
    }

    svc_bool2!("isActive", "isActiveSync", service::is_active);
    svc_bool2!("isEnabled", "isEnabledSync", service::is_enabled);
    svc_void2!("start", "startSync", service::start);
    svc_void2!("stop", "stopSync", service::stop);
    svc_void2!("restart", "restartSync", service::restart);
    svc_void2!("reload", "reloadSync", service::reload);
    svc_void2!("enable", "enableSync", service::enable);
    svc_void2!("disable", "disableSync", service::disable);

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

super::platform_module_def!(
    OsKeyringModule,
    KEYRING_SPECIFIER,
    KEYRING_EXPORTS,
    os_keyring
);
super::platform_module_def!(
    OsServiceModule,
    SERVICE_SPECIFIER,
    SERVICE_EXPORTS,
    os_service
);
