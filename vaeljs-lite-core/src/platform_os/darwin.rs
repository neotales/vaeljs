//! QuickJS native bindings for `vael:darwin/keychain` and
//! `vael:darwin/launchd`.

#![forbid(unsafe_code)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, TypedArray, Value, function::Rest,
    object::Property,
};
use vaeljs_std::darwin::keychain::{self, KeychainAccessible, KeychainItem, KeychainOptions};
use vaeljs_std::darwin::launchd::{self, Domain, LaunchdJob, LaunchdPlistSpec, LaunchdStatus};
use vaeljs_std::darwin::{DarwinError, DarwinErrorCode};
use zeroize::Zeroizing;

use super::{
    MAX_STRING_ARG_BYTES, define_method, define_prop, freeze_obj, new_null_obj,
    parse_required_options_with_key_limit, parse_required_options_with_keys,
    read_opt_str_with_invalid_code, read_secret_bytes_with_invalid_code, read_strict_bool,
    read_strict_str_with_invalid_code, run_async, set_opt_i64, set_opt_str, shield_then_obj,
    shield_then_value, str_map_to_frozen_obj,
};
use crate::native::{
    catch_to_rejected_promise, freeze_native, own_array_element, parse_options_with_keys,
    throw_coded_error,
};

const MAX_LAUNCHD_ARGS: usize = 4_096;

pub(crate) const KEYCHAIN_SPECIFIER: &str = "vael:darwin/keychain";
pub(crate) const KEYCHAIN_EXPORTS: &[&str] = &[
    "isAvailable",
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

pub(crate) const LAUNCHD_SPECIFIER: &str = "vael:darwin/launchd";
pub(crate) const LAUNCHD_EXPORTS: &[&str] = &[
    "isAvailable",
    "list",
    "listSync",
    "status",
    "statusSync",
    "bootstrap",
    "bootstrapSync",
    "bootout",
    "bootoutSync",
    "kickstart",
    "kickstartSync",
    "enable",
    "enableSync",
    "disable",
    "disableSync",
    "renderPlist",
    "parseLaunchctlList",
    "parseLaunchctlPrint",
];

fn throw_darwin_err(ctx: &Ctx<'_>, err: &DarwinError) -> rquickjs::Error {
    throw_coded_error(ctx, None, err.code().as_str(), &err.to_string())
}

fn read_darwin_str<'js>(ctx: &Ctx<'js>, val: &Value<'js>, type_msg: &str) -> Result<String> {
    // Unpaired surrogates carry the Darwin-specific
    // `VAEL_DARWIN_INVALID_INPUT` code, matching V8.
    read_strict_str_with_invalid_code(
        ctx,
        val,
        type_msg,
        MAX_STRING_ARG_BYTES,
        DarwinErrorCode::LimitExceeded.as_str(),
        DarwinErrorCode::InvalidInput.as_str(),
    )
}

fn parse_keychain_opts<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<KeychainOptions> {
    let mut opts = KeychainOptions::default();
    parse_options_with_keys(
        ctx,
        val,
        "options must be a plain object",
        &["label", "comment", "accessGroup", "accessible"],
        |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "label" => opts.label = Some(read_darwin_str(ctx, v, "label must be a string")?),
                "comment" => {
                    opts.comment = Some(read_darwin_str(ctx, v, "comment must be a string")?)
                }
                "accessGroup" => {
                    opts.access_group =
                        Some(read_darwin_str(ctx, v, "accessGroup must be a string")?)
                }
                "accessible" => {
                    let s = read_darwin_str(ctx, v, "accessible must be a string")?;
                    opts.accessible =
                        Some(KeychainAccessible::parse(&s).map_err(|e| throw_darwin_err(ctx, &e))?);
                }
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        "unknown property in KeychainOptions",
                    ));
                }
            }
            Ok(())
        },
    )?;
    Ok(opts)
}

fn parse_domain_str(s: &str) -> std::result::Result<Domain, DarwinError> {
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

fn parse_domain<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Domain> {
    let s = read_strict_str_with_invalid_code(
        ctx,
        val,
        "domain must be a string",
        64,
        DarwinErrorCode::InvalidInput.as_str(),
        DarwinErrorCode::InvalidInput.as_str(),
    )?;
    parse_domain_str(&s).map_err(|e| throw_darwin_err(ctx, &e))
}

fn parse_opt_domain<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<Option<Domain>> {
    match val {
        None => Ok(None),
        Some(v) if v.is_undefined() => Ok(None),
        Some(v) => parse_domain(ctx, v).map(Some),
    }
}

fn parse_launchd_spec<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<LaunchdPlistSpec> {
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
    // Cumulative aggregate cap across ALL rendered strings, charged
    // before each field is retained.
    let aggregate = Cell::new(0usize);
    let charge = |ctx: &Ctx<'_>, additional: usize| -> Result<()> {
        let total = aggregate.get().saturating_add(additional);
        aggregate.set(total);
        if total > vaeljs_std::darwin::plist::MAX_PLIST_BYTES {
            return Err(throw_coded_error(
                ctx,
                None,
                DarwinErrorCode::LimitExceeded.as_str(),
                "launchd plist aggregate bytes exceed limit",
            ));
        }
        Ok(())
    };

    parse_required_options_with_keys(
        ctx,
        val,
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
        |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "label" => {
                    let s = read_darwin_str(ctx, v, "label must be a string")?;
                    charge(ctx, s.len())?;
                    label = Some(s);
                }
                "programArguments" => {
                    if v.is_proxy() {
                        return Err(Exception::throw_type(
                            ctx,
                            "programArguments must be an array",
                        ));
                    }
                    let arr = v.as_array().ok_or_else(|| {
                        Exception::throw_type(ctx, "programArguments must be an array")
                    })?;
                    let len = arr.len();
                    if len > MAX_LAUNCHD_ARGS {
                        return Err(throw_coded_error(
                            ctx,
                            None,
                            DarwinErrorCode::LimitExceeded.as_str(),
                            "programArguments exceeds maximum argument count",
                        ));
                    }
                    let mut out = Vec::with_capacity(len);
                    for idx in 0..len {
                        let elem = own_array_element(
                            ctx,
                            arr,
                            idx as u32,
                            "programArguments must not contain accessor properties",
                        )?
                        .ok_or_else(|| {
                            Exception::throw_type(ctx, "programArguments must be a dense array")
                        })?;
                        let arg = read_darwin_str(
                            ctx,
                            &elem,
                            "programArguments elements must be strings",
                        )?;
                        charge(ctx, arg.len())?;
                        out.push(arg);
                    }
                    program_arguments = Some(out);
                }
                "workingDirectory" => {
                    let s = read_darwin_str(ctx, v, "workingDirectory must be a string")?;
                    charge(ctx, s.len())?;
                    working_directory = Some(s);
                }
                "environmentVariables" => {
                    // Env-var keys are checked against the LIVE remaining
                    // launchd aggregate budget (recomputed per key from
                    // the aggregate cell) BEFORE conversion to Rust
                    // strings, and each key is charged BEFORE its value
                    // is read.
                    parse_required_options_with_key_limit(
                        ctx,
                        v,
                        "environmentVariables must be a plain object",
                        || {
                            vaeljs_std::darwin::plist::MAX_PLIST_BYTES
                                .saturating_sub(aggregate.get())
                        },
                        DarwinErrorCode::LimitExceeded.as_str(),
                        |ctx, ek, ev| {
                            if ev.is_undefined() {
                                return Ok(());
                            }
                            charge(ctx, ek.len())?;
                            let vs = read_darwin_str(
                                ctx,
                                ev,
                                "environmentVariables values must be strings",
                            )?;
                            charge(ctx, vs.len())?;
                            environment_variables.insert(ek.to_owned(), vs);
                            Ok(())
                        },
                    )?;
                }
                "runAtLoad" => {
                    run_at_load = Some(read_strict_bool(ctx, v, "runAtLoad must be a boolean")?);
                }
                "keepAlive" => {
                    keep_alive = Some(read_strict_bool(ctx, v, "keepAlive must be a boolean")?);
                }
                "standardOutPath" => {
                    let s = read_darwin_str(ctx, v, "standardOutPath must be a string")?;
                    charge(ctx, s.len())?;
                    standard_out_path = Some(s);
                }
                "standardErrorPath" => {
                    let s = read_darwin_str(ctx, v, "standardErrorPath must be a string")?;
                    charge(ctx, s.len())?;
                    standard_error_path = Some(s);
                }
                "userName" => {
                    let s = read_darwin_str(ctx, v, "userName must be a string")?;
                    charge(ctx, s.len())?;
                    user_name = Some(s);
                }
                "groupName" => {
                    let s = read_darwin_str(ctx, v, "groupName must be a string")?;
                    charge(ctx, s.len())?;
                    group_name = Some(s);
                }
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        "unknown property in LaunchdPlistSpec",
                    ));
                }
            }
            Ok(())
        },
    )?;

    let label = label.ok_or_else(|| Exception::throw_type(ctx, "spec.label must be a string"))?;
    let program_arguments = program_arguments
        .ok_or_else(|| Exception::throw_type(ctx, "spec.programArguments must be an array"))?;

    Ok(LaunchdPlistSpec {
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
    })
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

fn keychain_items_to_js<'js>(ctx: &Ctx<'js>, items: Vec<KeychainItem>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, item) in items.into_iter().enumerate() {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "service", item.service.as_str())?;
        define_prop(&obj, "account", item.account.as_str())?;
        set_opt_str(ctx, &obj, "label", item.label.as_deref())?;
        set_opt_str(ctx, &obj, "comment", item.comment.as_deref())?;
        set_opt_str(ctx, &obj, "accessGroup", item.access_group.as_deref())?;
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

fn launchd_jobs_to_js<'js>(ctx: &Ctx<'js>, jobs: Vec<LaunchdJob>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, job) in jobs.into_iter().enumerate() {
        let obj = new_null_obj(ctx)?;
        match job.pid {
            Some(p) => define_prop(&obj, "pid", f64::from(p))?,
            None => define_prop(&obj, "pid", Value::new_null(ctx.clone()))?,
        }
        define_prop(&obj, "status", f64::from(job.status))?;
        define_prop(&obj, "label", job.label.as_str())?;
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

fn launchd_status_to_js<'js>(ctx: &Ctx<'js>, st: LaunchdStatus) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "label", st.label.as_str())?;
    define_prop(&obj, "state", st.state.as_str())?;
    match st.pid {
        Some(p) => define_prop(&obj, "pid", f64::from(p))?,
        None => define_prop(&obj, "pid", Value::new_null(ctx.clone()))?,
    }
    set_opt_i64(ctx, &obj, "lastExitCode", st.last_exit_code.map(i64::from))?;
    set_opt_str(ctx, &obj, "program", st.program.as_deref())?;
    set_opt_str(ctx, &obj, "path", st.path.as_deref())?;
    let props = str_map_to_frozen_obj(ctx, &st.properties)?;
    define_prop(&obj, "properties", props)?;
    freeze_obj(ctx, obj)
}

pub(crate) fn keychain_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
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
            Ok(keychain::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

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
                let svc = read_darwin_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_darwin_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_keychain_opts(ctx, args.0.get(2))?;
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || keychain::get_secret(&svc, &acct, Some(&opts)),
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
            let svc = read_darwin_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_darwin_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_keychain_opts(&ctx, args.0.get(2))?;
            let res = keychain::get_secret(&svc, &acct, Some(&opts))
                .map_err(|e| throw_darwin_err(&ctx, &e))?;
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
                let svc = read_darwin_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_darwin_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_keychain_opts(ctx, args.0.get(2))?;
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || keychain::get_secret_string(&svc, &acct, Some(&opts)),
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
            let svc = read_darwin_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_darwin_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_keychain_opts(&ctx, args.0.get(2))?;
            let res = keychain::get_secret_string(&svc, &acct, Some(&opts))
                .map_err(|e| throw_darwin_err(&ctx, &e))?;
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
                let svc = read_darwin_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_darwin_str(ctx, &args.0[1], "account must be a string")?;
                let sec = read_secret_bytes_with_invalid_code(
                    ctx,
                    &args.0[2],
                    DarwinErrorCode::LimitExceeded.as_str(),
                    DarwinErrorCode::InvalidInput.as_str(),
                )?;
                let opts = parse_keychain_opts(ctx, args.0.get(3))?;
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || keychain::save_secret(&svc, &acct, &sec, Some(&opts)),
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
            let svc = read_darwin_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_darwin_str(&ctx, &args.0[1], "account must be a string")?;
            let sec = read_secret_bytes_with_invalid_code(
                &ctx,
                &args.0[2],
                DarwinErrorCode::LimitExceeded.as_str(),
                DarwinErrorCode::InvalidInput.as_str(),
            )?;
            let opts = parse_keychain_opts(&ctx, args.0.get(3))?;
            keychain::save_secret(&svc, &acct, &sec, Some(&opts))
                .map_err(|e| throw_darwin_err(&ctx, &e))?;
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
                let svc = read_darwin_str(ctx, &args.0[0], "service must be a string")?;
                let acct = read_darwin_str(ctx, &args.0[1], "account must be a string")?;
                let opts = parse_keychain_opts(ctx, args.0.get(2))?;
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || keychain::remove_secret(&svc, &acct, Some(&opts)),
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
            let svc = read_darwin_str(&ctx, &args.0[0], "service must be a string")?;
            let acct = read_darwin_str(&ctx, &args.0[1], "account must be a string")?;
            let opts = parse_keychain_opts(&ctx, args.0.get(2))?;
            keychain::remove_secret(&svc, &acct, Some(&opts))
                .map_err(|e| throw_darwin_err(&ctx, &e))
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
                    DarwinErrorCode::LimitExceeded.as_str(),
                    DarwinErrorCode::InvalidInput.as_str(),
                )?;
                let opts = parse_keychain_opts(ctx, args.0.get(1))?;
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || keychain::list_secrets(svc.as_deref(), Some(&opts)),
                    keychain_items_to_js,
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
                DarwinErrorCode::LimitExceeded.as_str(),
                DarwinErrorCode::InvalidInput.as_str(),
            )?;
            let opts = parse_keychain_opts(&ctx, args.0.get(1))?;
            let items = keychain::list_secrets(svc.as_deref(), Some(&opts))
                .map_err(|e| throw_darwin_err(&ctx, &e))?;
            keychain_items_to_js(&ctx, items)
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
                let svc = read_darwin_str(ctx, &args.0[0], "service must be a string")?;
                let opts = parse_keychain_opts(ctx, args.0.get(1))?;
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || keychain::list_accounts(&svc, Some(&opts)),
                    |ctx, items| super::strings_to_frozen_array(ctx, &items),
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
            let svc = read_darwin_str(&ctx, &args.0[0], "service must be a string")?;
            let opts = parse_keychain_opts(&ctx, args.0.get(1))?;
            let items = keychain::list_accounts(&svc, Some(&opts))
                .map_err(|e| throw_darwin_err(&ctx, &e))?;
            super::strings_to_frozen_array(&ctx, &items)
        },
    )?;
    define_method(&obj, "listAccountsSync", list_accounts_sync, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn launchd_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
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
            Ok(launchd::is_available())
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
                let dom = parse_opt_domain(ctx, args.0.first())?;
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || launchd::list(dom),
                    launchd_jobs_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "list", list, 0)?;

    let list_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() > 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "listSync takes at most 1 argument",
                ));
            }
            let dom = parse_opt_domain(&ctx, args.0.first())?;
            let jobs = launchd::list(dom).map_err(|e| throw_darwin_err(&ctx, &e))?;
            launchd_jobs_to_js(&ctx, jobs)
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
                let dom = parse_domain(ctx, &args.0[0])?;
                let label = read_darwin_str(ctx, &args.0[1], "label must be a string")?;
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || launchd::status(dom, &label),
                    launchd_status_to_js,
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
            let dom = parse_domain(&ctx, &args.0[0])?;
            let label = read_darwin_str(&ctx, &args.0[1], "label must be a string")?;
            let st = launchd::status(dom, &label).map_err(|e| throw_darwin_err(&ctx, &e))?;
            launchd_status_to_js(&ctx, st)
        },
    )?;
    define_method(&obj, "statusSync", status_sync, 2)?;

    let bootstrap = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 2 {
                    return Err(Exception::throw_type(ctx, "bootstrap takes 2 arguments"));
                }
                let dom = parse_domain(ctx, &args.0[0])?;
                let p = read_darwin_str(ctx, &args.0[1], "plistPath must be a string")?;
                let pb = PathBuf::from(p);
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || launchd::bootstrap(dom, &pb),
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "bootstrap", bootstrap, 2)?;

    let bootstrap_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "bootstrapSync takes 2 arguments",
                ));
            }
            let dom = parse_domain(&ctx, &args.0[0])?;
            let p = read_darwin_str(&ctx, &args.0[1], "plistPath must be a string")?;
            launchd::bootstrap(dom, &PathBuf::from(p)).map_err(|e| throw_darwin_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "bootstrapSync", bootstrap_sync, 2)?;

    macro_rules! launchd_void2 {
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
                        let dom = parse_domain(ctx, &args.0[0])?;
                        let label = read_darwin_str(ctx, &args.0[1], "label must be a string")?;
                        run_async(
                            ctx,
                            DarwinErrorCode::System.as_str(),
                            move || $rust_fn(dom, &label),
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
                    let dom = parse_domain(&ctx, &args.0[0])?;
                    let label = read_darwin_str(&ctx, &args.0[1], "label must be a string")?;
                    $rust_fn(dom, &label).map_err(|e| throw_darwin_err(&ctx, &e))?;
                    Ok(Value::new_undefined(ctx))
                },
            )?;
            define_method(&obj, $sync_name, fs, 2)?;
        }};
    }

    launchd_void2!("bootout", "bootoutSync", launchd::bootout);

    let kickstart = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() < 2 || args.0.len() > 3 {
                    return Err(Exception::throw_type(
                        ctx,
                        "kickstart takes 2 or 3 arguments",
                    ));
                }
                let dom = parse_domain(ctx, &args.0[0])?;
                let label = read_darwin_str(ctx, &args.0[1], "label must be a string")?;
                let kill_existing = match args.0.get(2) {
                    None => false,
                    Some(v) if v.is_undefined() => false,
                    Some(v) => read_strict_bool(ctx, v, "killExisting must be a boolean")?,
                };
                run_async(
                    ctx,
                    DarwinErrorCode::System.as_str(),
                    move || launchd::kickstart(dom, &label, kill_existing),
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "kickstart", kickstart, 2)?;

    let kickstart_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() < 2 || args.0.len() > 3 {
                return Err(Exception::throw_type(
                    &ctx,
                    "kickstartSync takes 2 or 3 arguments",
                ));
            }
            let dom = parse_domain(&ctx, &args.0[0])?;
            let label = read_darwin_str(&ctx, &args.0[1], "label must be a string")?;
            let kill_existing = match args.0.get(2) {
                None => false,
                Some(v) if v.is_undefined() => false,
                Some(v) => read_strict_bool(&ctx, v, "killExisting must be a boolean")?,
            };
            launchd::kickstart(dom, &label, kill_existing)
                .map_err(|e| throw_darwin_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "kickstartSync", kickstart_sync, 2)?;

    launchd_void2!("enable", "enableSync", launchd::enable);
    launchd_void2!("disable", "disableSync", launchd::disable);

    let render_plist = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "renderPlist takes 1 argument"));
            }
            let spec = parse_launchd_spec(&ctx, &args.0[0])?;
            let bytes = launchd::render_plist(&spec).map_err(|e| throw_darwin_err(&ctx, &e))?;
            let val = TypedArray::<u8>::new_copy(ctx.clone(), &bytes)?.into_value();
            shield_then_value(&ctx, &val)?;
            Ok(val)
        },
    )?;
    define_method(&obj, "renderPlist", render_plist, 1)?;

    let parse_list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseLaunchctlList takes 1 argument",
                ));
            }
            let text = read_darwin_str(&ctx, &args.0[0], "text must be a string")?;
            launchd_jobs_to_js(&ctx, launchd::parse_launchctl_list(&text))
        },
    )?;
    define_method(&obj, "parseLaunchctlList", parse_list, 1)?;

    let parse_print = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseLaunchctlPrint takes 2 arguments",
                ));
            }
            let label = read_darwin_str(&ctx, &args.0[0], "label must be a string")?;
            let text = read_darwin_str(&ctx, &args.0[1], "text must be a string")?;
            launchd_status_to_js(&ctx, launchd::parse_launchctl_print(&label, &text))
        },
    )?;
    define_method(&obj, "parseLaunchctlPrint", parse_print, 2)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

super::platform_module_def!(
    DarwinKeychainModule,
    KEYCHAIN_SPECIFIER,
    KEYCHAIN_EXPORTS,
    darwin_keychain
);
super::platform_module_def!(
    DarwinLaunchdModule,
    LAUNCHD_SPECIFIER,
    LAUNCHD_EXPORTS,
    darwin_launchd
);
