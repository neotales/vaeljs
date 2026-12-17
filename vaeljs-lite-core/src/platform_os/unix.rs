//! QuickJS native bindings for `vael:unix/user`, `vael:unix/signals`, and
//! `vael:unix/rlimit`.

#![forbid(unsafe_code)]

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, Value, function::Rest, object::Property,
};
use vaeljs_std::unix::rlimit::{self, RLimit, Resource};
use vaeljs_std::unix::signals::{self, KillOptions, Signal};
use vaeljs_std::unix::user::{self, GroupEntry, LookupKey, PasswdEntry};
use vaeljs_std::unix::{UnixError, UnixErrorCode};

use super::{
    MAX_SAFE_INTEGER_F64, define_method, define_prop, freeze_obj, new_null_obj, read_int_range,
    read_strict_bool, read_strict_str, run_async, set_opt_str, set_opt_u64, shield_then_obj,
    strings_to_frozen_array,
};
use crate::native::{catch_to_rejected_promise, freeze_native, parse_options, throw_coded_error};

pub(crate) const USER_SPECIFIER: &str = "vael:unix/user";
pub(crate) const USER_EXPORTS: &[&str] = &[
    "isAvailable",
    "uid",
    "euid",
    "gid",
    "egid",
    "groups",
    "groupsSync",
    "getPasswd",
    "getPasswdSync",
    "getGroup",
    "getGroupSync",
    "umask",
];

pub(crate) const SIGNALS_SPECIFIER: &str = "vael:unix/signals";
pub(crate) const SIGNALS_EXPORTS: &[&str] = &[
    "UnixSignal",
    "isAvailable",
    "listSignals",
    "signalNumber",
    "signalName",
    "kill",
    "raise",
];

pub(crate) const RLIMIT_SPECIFIER: &str = "vael:unix/rlimit";
pub(crate) const RLIMIT_EXPORTS: &[&str] = &["isAvailable", "get", "set"];

fn throw_unix_err(ctx: &Ctx<'_>, err: &UnixError) -> rquickjs::Error {
    throw_coded_error(ctx, None, err.code().as_str(), &err.to_string())
}

enum OwnedLookupKey {
    Id(u32),
    Name(String),
}

impl OwnedLookupKey {
    fn as_ref(&self) -> LookupKey<'_> {
        match self {
            Self::Id(id) => LookupKey::Id(*id),
            Self::Name(name) => LookupKey::Name(name),
        }
    }
}

fn read_lookup_key<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<OwnedLookupKey> {
    if val.is_number() {
        let n = read_int_range(
            ctx,
            val,
            0,
            i64::from(u32::MAX),
            "idOrName must be a number or string",
            "numeric UID/GID is out of range (0..=4294967295)",
        )?;
        Ok(OwnedLookupKey::Id(n as u32))
    } else if val.is_string() {
        let s = read_strict_str(
            ctx,
            val,
            "idOrName must be a number or string",
            64,
            UnixErrorCode::InvalidInput.as_str(),
        )?;
        if s.len() > 64 {
            return Err(Exception::throw_type(ctx, "name exceeds 64 bytes"));
        }
        Ok(OwnedLookupKey::Name(s))
    } else {
        Err(Exception::throw_type(
            ctx,
            "idOrName must be a number or string",
        ))
    }
}

fn passwd_to_js<'js>(ctx: &Ctx<'js>, opt: Option<PasswdEntry>) -> Result<Value<'js>> {
    match opt {
        None => Ok(Value::new_null(ctx.clone())),
        Some(entry) => {
            let obj = new_null_obj(ctx)?;
            define_prop(&obj, "name", entry.name.as_str())?;
            define_prop(&obj, "uid", f64::from(entry.uid))?;
            define_prop(&obj, "gid", f64::from(entry.gid))?;
            set_opt_str(ctx, &obj, "gecos", entry.gecos.as_deref())?;
            define_prop(&obj, "dir", entry.dir.as_str())?;
            define_prop(&obj, "shell", entry.shell.as_str())?;
            freeze_obj(ctx, obj)
        }
    }
}

fn group_to_js<'js>(ctx: &Ctx<'js>, opt: Option<GroupEntry>) -> Result<Value<'js>> {
    match opt {
        None => Ok(Value::new_null(ctx.clone())),
        Some(entry) => {
            let obj = new_null_obj(ctx)?;
            define_prop(&obj, "name", entry.name.as_str())?;
            define_prop(&obj, "gid", f64::from(entry.gid))?;
            let members = strings_to_frozen_array(ctx, &entry.members)?;
            define_prop(&obj, "members", members)?;
            freeze_obj(ctx, obj)
        }
    }
}

fn u32_vec_to_js<'js>(ctx: &Ctx<'js>, items: Vec<u32>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, n) in items.into_iter().enumerate() {
        arr.as_object().prop(
            idx as u32,
            Property::from(f64::from(n))
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

fn rlimit_to_js<'js>(ctx: &Ctx<'js>, rl: RLimit) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    set_opt_u64(ctx, &obj, "soft", rl.soft)?;
    set_opt_u64(ctx, &obj, "hard", rl.hard)?;
    freeze_obj(ctx, obj)
}

fn parse_signal_target<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
) -> Result<std::result::Result<Signal, i32>> {
    if val.is_number() {
        let num = val
            .as_number()
            .ok_or_else(|| Exception::throw_type(ctx, "signal must be a string or number"))?;
        if !num.is_finite() || num.fract() != 0.0 || !(0.0..=64.0).contains(&num) {
            return Err(Exception::throw_range(
                ctx,
                "signal number must be an integer in 0..=64",
            ));
        }
        return Ok(Err(num as i32));
    }
    Ok(Ok(parse_signal(ctx, val)?))
}

fn parse_signal<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Signal> {
    let name = read_strict_str(
        ctx,
        val,
        "signal must be a string",
        64,
        UnixErrorCode::InvalidInput.as_str(),
    )?;
    Signal::from_name(&name)
        .ok_or_else(|| throw_unix_err(ctx, &UnixError::InvalidInput(signals::UNRECOGNIZED_SIGNAL)))
}

fn parse_resource<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Resource> {
    let name = read_strict_str(
        ctx,
        val,
        "resource must be a string",
        128,
        UnixErrorCode::InvalidInput.as_str(),
    )?;
    Resource::from_name(&name).ok_or_else(|| {
        throw_unix_err(
            ctx,
            &UnixError::InvalidInput("unrecognized rlimit resource"),
        )
    })
}

fn read_opt_limit<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Option<u64>> {
    if val.is_null() {
        Ok(None)
    } else if val.is_number() {
        let n = read_int_range(
            ctx,
            val,
            0,
            MAX_SAFE_INTEGER_F64 as i64,
            "limit must be a number or null",
            "limit must be a non-negative safe integer",
        )?;
        Ok(Some(n as u64))
    } else {
        Err(Exception::throw_type(ctx, "limit must be a number or null"))
    }
}

pub(crate) fn user_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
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
            Ok(user::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    macro_rules! id_fn {
        ($name:literal, $rust_fn:path) => {{
            let f = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<f64> {
                    if !args.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($name, " takes no arguments"),
                        ));
                    }
                    let id = $rust_fn().map_err(|e| throw_unix_err(&ctx, &e))?;
                    Ok(f64::from(id))
                },
            )?;
            define_method(&obj, $name, f, 0)?;
        }};
    }

    id_fn!("uid", user::uid);
    id_fn!("euid", user::euid);
    id_fn!("gid", user::gid);
    id_fn!("egid", user::egid);

    let groups = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if !args.0.is_empty() {
                    return Err(Exception::throw_type(ctx, "groups takes no arguments"));
                }
                run_async(
                    ctx,
                    UnixErrorCode::NoRuntime.as_str(),
                    user::groups,
                    u32_vec_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "groups", groups, 0)?;

    let groups_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "groupsSync takes no arguments"));
            }
            let g = user::groups().map_err(|e| throw_unix_err(&ctx, &e))?;
            u32_vec_to_js(&ctx, g)
        },
    )?;
    define_method(&obj, "groupsSync", groups_sync, 0)?;

    let get_passwd = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "getPasswd takes 1 argument"));
                }
                let key = read_lookup_key(ctx, &args.0[0])?;
                if !super::try_acquire_nss() {
                    return Err(crate::native::throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNIX_BUSY",
                        "too many concurrent user lookups",
                    ));
                }
                let permit = super::NssPermit;
                run_async(
                    ctx,
                    UnixErrorCode::NoRuntime.as_str(),
                    move || {
                        let _permit = permit;
                        user::get_passwd(key.as_ref())
                    },
                    passwd_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "getPasswd", get_passwd, 1)?;

    let get_passwd_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "getPasswdSync takes 1 argument",
                ));
            }
            let key = read_lookup_key(&ctx, &args.0[0])?;
            let entry = user::get_passwd(key.as_ref()).map_err(|e| throw_unix_err(&ctx, &e))?;
            passwd_to_js(&ctx, entry)
        },
    )?;
    define_method(&obj, "getPasswdSync", get_passwd_sync, 1)?;

    let get_group = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "getGroup takes 1 argument"));
                }
                let key = read_lookup_key(ctx, &args.0[0])?;
                if !super::try_acquire_nss() {
                    return Err(crate::native::throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNIX_BUSY",
                        "too many concurrent group lookups",
                    ));
                }
                let permit = super::NssPermit;
                run_async(
                    ctx,
                    UnixErrorCode::NoRuntime.as_str(),
                    move || {
                        let _permit = permit;
                        user::get_group(key.as_ref())
                    },
                    group_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "getGroup", get_group, 1)?;

    let get_group_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "getGroupSync takes 1 argument"));
            }
            let key = read_lookup_key(&ctx, &args.0[0])?;
            let entry = user::get_group(key.as_ref()).map_err(|e| throw_unix_err(&ctx, &e))?;
            group_to_js(&ctx, entry)
        },
    )?;
    define_method(&obj, "getGroupSync", get_group_sync, 1)?;

    let umask = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<f64> {
            if args.0.len() > 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "umask takes at most 1 argument",
                ));
            }
            let mask = match args.0.first() {
                None => None,
                Some(v) if v.is_undefined() => None,
                Some(v) => Some(read_int_range(
                    &ctx,
                    v,
                    0,
                    i64::from(u32::MAX),
                    "mask must be a number",
                    "mask is out of range",
                )? as u32),
            };
            let is_worker = ctx
                .userdata::<crate::vael::VaelState>()
                .ok_or(rquickjs::Error::Unknown)?
                .is_worker;
            let prev =
                user::umask_for_role(is_worker, mask).map_err(|e| throw_unix_err(&ctx, &e))?;
            Ok(f64::from(prev))
        },
    )?;
    define_method(&obj, "umask", umask, 0)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn signals_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let sig_enum = new_null_obj(ctx)?;
    for s in Signal::all() {
        define_prop(&sig_enum, s.as_str(), s.as_str())?;
    }
    let frozen_enum = freeze_obj(ctx, sig_enum)?;
    define_prop(&obj, "UnixSignal", frozen_enum)?;

    let is_avail = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            Ok(signals::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let list_signals = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "listSignals takes no arguments",
                ));
            }
            fn cached_names() -> &'static [String] {
                static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
                NAMES.get_or_init(|| {
                    Signal::all()
                        .iter()
                        .map(|s| s.as_str().to_owned())
                        .collect()
                })
            }
            strings_to_frozen_array(&ctx, cached_names())
        },
    )?;
    define_method(&obj, "listSignals", list_signals, 0)?;

    let signal_number = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<f64> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "signalNumber takes 1 argument"));
            }
            let sig = parse_signal(&ctx, &args.0[0])?;
            let n = sig.number().map_err(|e| throw_unix_err(&ctx, &e))?;
            Ok(f64::from(n))
        },
    )?;
    define_method(&obj, "signalNumber", signal_number, 1)?;

    let signal_name = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "signalName takes 1 argument"));
            }
            if !args.0[0].is_number() {
                return Err(Exception::throw_type(&ctx, "signal must be a number"));
            }
            let num = args.0[0].as_number().unwrap_or(f64::NAN);
            if !num.is_finite() || num.fract() != 0.0 {
                return Err(Exception::throw_range(
                    &ctx,
                    "signal number must be an integer",
                ));
            }
            let num = num as i32;
            match Signal::from_number(num) {
                Some(sig) => Ok(rquickjs::String::from_str(ctx, sig.as_str())?.into_value()),
                None => Ok(Value::new_null(ctx)),
            }
        },
    )?;
    define_method(&obj, "signalName", signal_name, 1)?;

    let kill = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if ctx
                .userdata::<crate::vael::VaelState>()
                .is_some_and(|state| state.is_worker)
            {
                return Err(throw_coded_error(
                    &ctx,
                    None,
                    "VAEL_UNIX_PERMISSION_DENIED",
                    "workers cannot signal other processes",
                ));
            }
            if args.0.len() < 2 || args.0.len() > 3 {
                return Err(Exception::throw_type(&ctx, "kill takes 2 or 3 arguments"));
            }
            let pid = read_int_range(
                &ctx,
                &args.0[0],
                i64::from(i32::MIN),
                i64::from(i32::MAX),
                "pidOrPgid must be a number",
                "pidOrPgid must be a 32-bit signed integer",
            )? as i32;
            let sig = parse_signal_target(&ctx, &args.0[1])?;
            let mut opts = KillOptions::default();
            parse_options(
                &ctx,
                args.0.get(2),
                "options must be a plain object",
                |ctx, k, v| {
                    if v.is_undefined() {
                        return Ok(());
                    }
                    match k {
                        "allowBroadcast" => {
                            opts.allow_broadcast =
                                read_strict_bool(ctx, v, "allowBroadcast must be a boolean")?;
                        }
                        "allowProcessGroup" => {
                            opts.allow_process_group =
                                read_strict_bool(ctx, v, "allowProcessGroup must be a boolean")?;
                        }
                        "allowSelfUncatchable" => {
                            opts.allow_self_uncatchable =
                                read_strict_bool(ctx, v, "allowSelfUncatchable must be a boolean")?;
                        }
                        _ => {
                            return Err(Exception::throw_type(
                                ctx,
                                "unknown property in KillOptions",
                            ));
                        }
                    }
                    Ok(())
                },
            )?;
            match sig {
                Ok(named) => signals::kill_with_options(pid, named, opts)
                    .map_err(|e| throw_unix_err(&ctx, &e))?,
                Err(num) => {
                    signals::kill_number(pid, num, opts).map_err(|e| throw_unix_err(&ctx, &e))?
                }
            };
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "kill", kill, 2)?;

    let raise = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if ctx
                .userdata::<crate::vael::VaelState>()
                .is_some_and(|state| state.is_worker)
            {
                return Err(throw_coded_error(
                    &ctx,
                    None,
                    "VAEL_UNIX_PERMISSION_DENIED",
                    "workers cannot raise process signals",
                ));
            }
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "raise takes 1 argument"));
            }
            match parse_signal_target(&ctx, &args.0[0])? {
                Ok(sig) => signals::raise(sig).map_err(|e| throw_unix_err(&ctx, &e))?,
                Err(num) => signals::raise_number(num).map_err(|e| throw_unix_err(&ctx, &e))?,
            }
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "raise", raise, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn rlimit_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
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
            Ok(rlimit::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let get = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "get takes 1 argument"));
            }
            let res = parse_resource(&ctx, &args.0[0])?;
            let rl = rlimit::get(res).map_err(|e| throw_unix_err(&ctx, &e))?;
            rlimit_to_js(&ctx, rl)
        },
    )?;
    define_method(&obj, "get", get, 1)?;

    let set = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 3 {
                return Err(Exception::throw_type(&ctx, "set takes 3 arguments"));
            }
            let res = parse_resource(&ctx, &args.0[0])?;
            let soft = read_opt_limit(&ctx, &args.0[1])?;
            let hard = read_opt_limit(&ctx, &args.0[2])?;
            let is_worker = ctx
                .userdata::<crate::vael::VaelState>()
                .map(|state| state.is_worker)
                .unwrap_or(false);
            rlimit::set_for_role(
                is_worker,
                res,
                soft,
                hard,
                rlimit::RLimitSetOptions::default(),
            )
            .map_err(|e| throw_unix_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "set", set, 3)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

super::platform_module_def!(UnixUserModule, USER_SPECIFIER, USER_EXPORTS, unix_user);
super::platform_module_def!(
    UnixSignalsModule,
    SIGNALS_SPECIFIER,
    SIGNALS_EXPORTS,
    unix_signals
);
super::platform_module_def!(
    UnixRlimitModule,
    RLIMIT_SPECIFIER,
    RLIMIT_EXPORTS,
    unix_rlimit
);
