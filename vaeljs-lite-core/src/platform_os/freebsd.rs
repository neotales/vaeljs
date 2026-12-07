//! QuickJS native bindings for `vael:freebsd/jails` and `vael:freebsd/rc`.

#![forbid(unsafe_code)]

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, Value, function::Rest, object::Property,
};
use vaeljs_std::freebsd::jails::{self, JailInfo};
use vaeljs_std::freebsd::rc::{self, RcServiceStatus, RcVarEntry};
use vaeljs_std::freebsd::{FreeBsdError, FreeBsdErrorCode};

use super::{
    MAX_STRING_ARG_BYTES, define_method, define_prop, freeze_obj, new_null_obj, read_int_range,
    read_strict_str, run_async, set_opt_str, str_map_to_frozen_obj, strings_to_frozen_array,
};
use crate::native::{catch_to_rejected_promise, freeze_native, throw_coded_error};

pub(crate) const JAILS_SPECIFIER: &str = "vael:freebsd/jails";
pub(crate) const JAILS_EXPORTS: &[&str] = &[
    "isAvailable",
    "isJailed",
    "currentJid",
    "list",
    "listSync",
    "get",
    "getSync",
    "parseJlsJson",
];

pub(crate) const RC_SPECIFIER: &str = "vael:freebsd/rc";
pub(crate) const RC_EXPORTS: &[&str] = &[
    "isAvailable",
    "list",
    "listSync",
    "status",
    "statusSync",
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
    "rcvar",
    "rcvarSync",
    "getSysrc",
    "getSysrcSync",
    "setSysrc",
    "setSysrcSync",
    "parseServiceList",
    "parseServiceStatus",
    "parseRcvar",
];

fn throw_freebsd_err(ctx: &Ctx<'_>, err: &FreeBsdError) -> rquickjs::Error {
    throw_coded_error(ctx, None, err.code().as_str(), &err.to_string())
}

fn read_freebsd_str<'js>(ctx: &Ctx<'js>, val: &Value<'js>, type_msg: &str) -> Result<String> {
    read_strict_str(
        ctx,
        val,
        type_msg,
        MAX_STRING_ARG_BYTES,
        FreeBsdErrorCode::LimitExceeded.as_str(),
    )
}

fn read_jail_id<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<String> {
    if val.is_number() {
        let n = read_int_range(
            ctx,
            val,
            0,
            i64::from(i32::MAX),
            "jidOrName must be a number or string",
            "numeric JID must be a non-negative 32-bit integer",
        )?;
        Ok(n.to_string())
    } else if val.is_string() {
        read_freebsd_str(ctx, val, "jidOrName must be a number or string")
    } else {
        Err(Exception::throw_type(
            ctx,
            "jidOrName must be a number or string",
        ))
    }
}

fn jail_to_js<'js>(ctx: &Ctx<'js>, jail: &JailInfo) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "jid", f64::from(jail.jid))?;
    define_prop(&obj, "name", jail.name.as_str())?;
    set_opt_str(ctx, &obj, "hostHostname", jail.host_hostname.as_deref())?;
    set_opt_str(ctx, &obj, "path", jail.path.as_deref())?;
    let ipv4 = strings_to_frozen_array(ctx, &jail.ipv4)?;
    define_prop(&obj, "ipv4", ipv4)?;
    let ipv6 = strings_to_frozen_array(ctx, &jail.ipv6)?;
    define_prop(&obj, "ipv6", ipv6)?;
    set_opt_str(ctx, &obj, "state", jail.state.as_deref())?;
    let raw = str_map_to_frozen_obj(ctx, &jail.raw)?;
    define_prop(&obj, "raw", raw)?;
    freeze_obj(ctx, obj)
}

fn jails_to_js<'js>(ctx: &Ctx<'js>, list: Vec<JailInfo>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, j) in list.iter().enumerate() {
        let val = jail_to_js(ctx, j)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(val).writable().enumerable().configurable(),
        )?;
    }
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

fn rc_status_to_js<'js>(ctx: &Ctx<'js>, st: RcServiceStatus) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "service", st.service.as_str())?;
    define_prop(&obj, "running", st.running)?;
    match st.pid {
        Some(p) => define_prop(&obj, "pid", f64::from(p))?,
        None => define_prop(&obj, "pid", Value::new_null(ctx.clone()))?,
    }
    define_prop(&obj, "output", st.output.as_str())?;
    freeze_obj(ctx, obj)
}

fn rcvars_to_js<'js>(ctx: &Ctx<'js>, list: Vec<RcVarEntry>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, e) in list.into_iter().enumerate() {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "name", e.name.as_str())?;
        define_prop(&obj, "value", e.value.as_str())?;
        set_opt_str(ctx, &obj, "defaultValue", e.default_value.as_deref())?;
        let frozen = freeze_obj(ctx, obj)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(frozen)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

pub(crate) fn jails_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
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
            Ok(jails::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let is_jailed = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "isJailed takes no arguments"));
            }
            jails::is_jailed().map_err(|e| throw_freebsd_err(&ctx, &e))
        },
    )?;
    define_method(&obj, "isJailed", is_jailed, 0)?;

    let current_jid = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<f64> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "currentJid takes no arguments"));
            }
            let jid = jails::current_jid().map_err(|e| throw_freebsd_err(&ctx, &e))?;
            Ok(f64::from(jid))
        },
    )?;
    define_method(&obj, "currentJid", current_jid, 0)?;

    let list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if !args.0.is_empty() {
                    return Err(Exception::throw_type(ctx, "list takes no arguments"));
                }
                run_async(
                    ctx,
                    FreeBsdErrorCode::System.as_str(),
                    jails::list,
                    jails_to_js,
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
            let items = jails::list().map_err(|e| throw_freebsd_err(&ctx, &e))?;
            jails_to_js(&ctx, items)
        },
    )?;
    define_method(&obj, "listSync", list_sync, 0)?;

    let get = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "get takes 1 argument"));
                }
                let id = read_jail_id(ctx, &args.0[0])?;
                run_async(
                    ctx,
                    FreeBsdErrorCode::System.as_str(),
                    move || jails::get(&id),
                    |ctx, opt| match opt {
                        Some(j) => jail_to_js(ctx, &j),
                        None => Ok(Value::new_null(ctx.clone())),
                    },
                )
            })
        },
    )?;
    define_method(&obj, "get", get, 1)?;

    let get_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "getSync takes 1 argument"));
            }
            let id = read_jail_id(&ctx, &args.0[0])?;
            let opt = jails::get(&id).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            match opt {
                Some(j) => jail_to_js(&ctx, &j),
                None => Ok(Value::new_null(ctx)),
            }
        },
    )?;
    define_method(&obj, "getSync", get_sync, 1)?;

    let parse = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "parseJlsJson takes 1 argument"));
            }
            let text = read_strict_str(
                &ctx,
                &args.0[0],
                "text must be a string",
                jails::MAX_JLS_JSON_BYTES,
                FreeBsdErrorCode::LimitExceeded.as_str(),
            )?;
            let items = jails::parse_jls_json(&text).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            jails_to_js(&ctx, items)
        },
    )?;
    define_method(&obj, "parseJlsJson", parse, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn rc_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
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
            Ok(rc::is_available())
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
                run_async(
                    ctx,
                    FreeBsdErrorCode::System.as_str(),
                    rc::list,
                    |ctx, items| strings_to_frozen_array(ctx, &items),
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
            let items = rc::list().map_err(|e| throw_freebsd_err(&ctx, &e))?;
            strings_to_frozen_array(&ctx, &items)
        },
    )?;
    define_method(&obj, "listSync", list_sync, 0)?;

    let status = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "status takes 1 argument"));
                }
                let svc = read_freebsd_str(ctx, &args.0[0], "service must be a string")?;
                run_async(
                    ctx,
                    FreeBsdErrorCode::System.as_str(),
                    move || rc::status(&svc),
                    rc_status_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "status", status, 1)?;

    let status_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "statusSync takes 1 argument"));
            }
            let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
            let st = rc::status(&svc).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            rc_status_to_js(&ctx, st)
        },
    )?;
    define_method(&obj, "statusSync", status_sync, 1)?;

    macro_rules! rc_void1 {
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
                        let svc = read_freebsd_str(ctx, &args.0[0], "service must be a string")?;
                        run_async(
                            ctx,
                            FreeBsdErrorCode::System.as_str(),
                            move || $rust_fn(&svc),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 1)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if args.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes 1 argument"),
                        ));
                    }
                    let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
                    $rust_fn(&svc).map_err(|e| throw_freebsd_err(&ctx, &e))?;
                    Ok(Value::new_undefined(ctx))
                },
            )?;
            define_method(&obj, $sync_name, fs, 1)?;
        }};
    }

    rc_void1!("start", "startSync", rc::start);
    rc_void1!("stop", "stopSync", rc::stop);
    rc_void1!("restart", "restartSync", rc::restart);
    rc_void1!("reload", "reloadSync", rc::reload);
    rc_void1!("enable", "enableSync", rc::enable);
    rc_void1!("disable", "disableSync", rc::disable);

    let rcvar = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "rcvar takes 1 argument"));
                }
                let svc = read_freebsd_str(ctx, &args.0[0], "service must be a string")?;
                run_async(
                    ctx,
                    FreeBsdErrorCode::System.as_str(),
                    move || rc::rcvar(&svc),
                    rcvars_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "rcvar", rcvar, 1)?;

    let rcvar_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "rcvarSync takes 1 argument"));
            }
            let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
            let vars = rc::rcvar(&svc).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            rcvars_to_js(&ctx, vars)
        },
    )?;
    define_method(&obj, "rcvarSync", rcvar_sync, 1)?;

    let get_sysrc = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "getSysrc takes 1 argument"));
                }
                let key = read_freebsd_str(ctx, &args.0[0], "key must be a string")?;
                run_async(
                    ctx,
                    FreeBsdErrorCode::System.as_str(),
                    move || rc::get_sysrc(&key),
                    |ctx, opt| match opt {
                        Some(s) => Ok(rquickjs::String::from_str(ctx.clone(), &s)?.into_value()),
                        None => Ok(Value::new_null(ctx.clone())),
                    },
                )
            })
        },
    )?;
    define_method(&obj, "getSysrc", get_sysrc, 1)?;

    let get_sysrc_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "getSysrcSync takes 1 argument"));
            }
            let key = read_freebsd_str(&ctx, &args.0[0], "key must be a string")?;
            let opt = rc::get_sysrc(&key).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            match opt {
                Some(s) => Ok(rquickjs::String::from_str(ctx.clone(), &s)?.into_value()),
                None => Ok(Value::new_null(ctx)),
            }
        },
    )?;
    define_method(&obj, "getSysrcSync", get_sysrc_sync, 1)?;

    let set_sysrc = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 2 {
                    return Err(Exception::throw_type(ctx, "setSysrc takes 2 arguments"));
                }
                let key = read_freebsd_str(ctx, &args.0[0], "key must be a string")?;
                let val = read_freebsd_str(ctx, &args.0[1], "value must be a string")?;
                run_async(
                    ctx,
                    FreeBsdErrorCode::System.as_str(),
                    move || rc::set_sysrc(&key, &val),
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "setSysrc", set_sysrc, 2)?;

    let set_sysrc_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "setSysrcSync takes 2 arguments",
                ));
            }
            let key = read_freebsd_str(&ctx, &args.0[0], "key must be a string")?;
            let val = read_freebsd_str(&ctx, &args.0[1], "value must be a string")?;
            rc::set_sysrc(&key, &val).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "setSysrcSync", set_sysrc_sync, 2)?;

    let parse_list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseServiceList takes 1 argument",
                ));
            }
            let text = read_freebsd_str(&ctx, &args.0[0], "text must be a string")?;
            strings_to_frozen_array(&ctx, &rc::parse_service_list(&text))
        },
    )?;
    define_method(&obj, "parseServiceList", parse_list, 1)?;

    let parse_status = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 4 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseServiceStatus takes 4 arguments",
                ));
            }
            let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
            let ec = read_int_range(
                &ctx,
                &args.0[1],
                i64::from(i32::MIN),
                i64::from(i32::MAX),
                "exitCode must be a number",
                "exitCode must be a 32-bit signed integer",
            )? as i32;
            let out = read_freebsd_str(&ctx, &args.0[2], "stdout must be a string")?;
            let err = read_freebsd_str(&ctx, &args.0[3], "stderr must be a string")?;
            rc_status_to_js(&ctx, rc::parse_service_status(&svc, ec, &out, &err))
        },
    )?;
    define_method(&obj, "parseServiceStatus", parse_status, 4)?;

    let parse_rcvar = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "parseRcvar takes 1 argument"));
            }
            let text = read_freebsd_str(&ctx, &args.0[0], "text must be a string")?;
            rcvars_to_js(&ctx, rc::parse_rcvar(&text))
        },
    )?;
    define_method(&obj, "parseRcvar", parse_rcvar, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

super::platform_module_def!(
    FreeBsdJailsModule,
    JAILS_SPECIFIER,
    JAILS_EXPORTS,
    freebsd_jails
);
super::platform_module_def!(FreeBsdRcModule, RC_SPECIFIER, RC_EXPORTS, freebsd_rc);
