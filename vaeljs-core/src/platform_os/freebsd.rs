//! V8 ops for `vael:freebsd/jails` and `vael:freebsd/rc`.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::freebsd::FreeBsdErrorCode;
use vaeljs_std::freebsd::jails::{self, JailInfo};
use vaeljs_std::freebsd::rc::{self, RcServiceStatus, RcVarEntry};

use super::{
    BindingError, JsInput, JsOutcome, MAX_STRING_ARG_BYTES, ParseV8Input, PlatformOsState, StrArg,
    ToV8Payload, freeze_str_array, freeze_str_map, freeze_val, null_obj, read_int_range, read_str,
    run_blocking, set_bool, set_i64_num, set_opt_str, set_prop, set_str, set_u64_num,
};

struct JailIdArg(String);
impl ParseV8Input for JailIdArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_number() {
            let n = read_int_range(
                scope,
                val,
                0,
                i64::from(i32::MAX),
                "jidOrName must be a number or string",
                "numeric JID must be a non-negative 32-bit integer",
            )?;
            Ok(Self(n.to_string()))
        } else if val.is_string() {
            read_str(
                scope,
                val,
                "jidOrName must be a number or string",
                MAX_STRING_ARG_BYTES,
            )
            .map(Self)
        } else {
            Err(BindingError::Type("jidOrName must be a number or string"))
        }
    }
}

struct I32Arg(i32);
impl ParseV8Input for I32Arg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let n = read_int_range(
            scope,
            val,
            i64::from(i32::MIN),
            i64::from(i32::MAX),
            "exitCode must be a number",
            "exitCode must be a 32-bit signed integer",
        )?;
        Ok(Self(n as i32))
    }
}

fn jail_info_to_v8<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    jail: &JailInfo,
) -> v8::Local<'a, v8::Value> {
    let obj = null_obj(scope);
    set_i64_num(scope, obj, "jid", i64::from(jail.jid));
    set_str(scope, obj, "name", &jail.name);
    set_opt_str(scope, obj, "hostHostname", jail.host_hostname.as_deref());
    set_opt_str(scope, obj, "path", jail.path.as_deref());
    let ipv4 = freeze_str_array(scope, &jail.ipv4);
    set_prop(scope, obj, "ipv4", ipv4);
    let ipv6 = freeze_str_array(scope, &jail.ipv6);
    set_prop(scope, obj, "ipv6", ipv6);
    set_opt_str(scope, obj, "state", jail.state.as_deref());
    let raw = freeze_str_map(scope, &jail.raw);
    set_prop(scope, obj, "raw", raw);
    freeze_val(scope, obj)
}

impl ToV8Payload for Vec<JailInfo> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<_> = self.iter().map(|j| jail_info_to_v8(scope, j)).collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

impl ToV8Payload for Option<JailInfo> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            Some(j) => jail_info_to_v8(scope, &j),
            None => v8::null(scope).into(),
        })
    }
}

impl ToV8Payload for RcServiceStatus {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let obj = null_obj(scope);
        set_str(scope, obj, "service", &self.service);
        set_bool(scope, obj, "running", self.running);
        match self.pid {
            Some(p) => set_u64_num(scope, obj, "pid", u64::from(p)),
            None => set_prop(scope, obj, "pid", v8::null(scope).into()),
        }
        set_str(scope, obj, "output", &self.output);
        Ok(freeze_val(scope, obj))
    }
}

impl ToV8Payload for Vec<RcVarEntry> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|e| {
                let obj = null_obj(scope);
                set_str(scope, obj, "name", &e.name);
                set_str(scope, obj, "value", &e.value);
                set_opt_str(scope, obj, "defaultValue", e.default_value.as_deref());
                freeze_val(scope, obj)
            })
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

// ---------- vael:freebsd/jails ----------

#[op2(fast)]
fn op_vael_freebsd_jails_is_available() -> bool {
    jails::is_available()
}

#[op2]
fn op_vael_freebsd_jails_is_jailed() -> JsOutcome<bool> {
    JsOutcome::from_res(jails::is_jailed())
}

#[op2]
fn op_vael_freebsd_jails_current_jid() -> JsOutcome<i32> {
    JsOutcome::from_res(jails::current_jid())
}

#[op2]
fn op_vael_freebsd_jails_list_sync() -> JsOutcome<Vec<JailInfo>> {
    JsOutcome::from_res(jails::list())
}

#[op2]
async fn op_vael_freebsd_jails_list(state: Rc<RefCell<OpState>>) -> JsOutcome<Vec<JailInfo>> {
    run_blocking(state, FreeBsdErrorCode::System.as_str(), jails::list).await
}

#[op2]
fn op_vael_freebsd_jails_get_sync(#[scoped] id: JsInput<JailIdArg>) -> JsOutcome<Option<JailInfo>> {
    match id.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(JailIdArg(s)) => JsOutcome::from_res(jails::get(&s)),
    }
}

#[op2]
async fn op_vael_freebsd_jails_get(
    state: Rc<RefCell<OpState>>,
    #[scoped] id: JsInput<JailIdArg>,
) -> JsOutcome<Option<JailInfo>> {
    match id.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(JailIdArg(s)) => {
            run_blocking(state, FreeBsdErrorCode::System.as_str(), move || {
                jails::get(&s)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_freebsd_jails_parse(#[scoped] text: JsInput<StrArg>) -> JsOutcome<Vec<JailInfo>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(t)) => JsOutcome::from_res(jails::parse_jls_json(&t)),
    }
}

// ---------- vael:freebsd/rc ----------

#[op2(fast)]
fn op_vael_freebsd_rc_is_available() -> bool {
    rc::is_available()
}

#[op2]
fn op_vael_freebsd_rc_list_sync() -> JsOutcome<Vec<String>> {
    JsOutcome::from_res(rc::list())
}

#[op2]
async fn op_vael_freebsd_rc_list(state: Rc<RefCell<OpState>>) -> JsOutcome<Vec<String>> {
    run_blocking(state, FreeBsdErrorCode::System.as_str(), rc::list).await
}

#[op2]
fn op_vael_freebsd_rc_status_sync(
    #[scoped] service: JsInput<StrArg>,
) -> JsOutcome<RcServiceStatus> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => JsOutcome::from_res(rc::status(&s)),
    }
}

#[op2]
async fn op_vael_freebsd_rc_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
) -> JsOutcome<RcServiceStatus> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => {
            run_blocking(state, FreeBsdErrorCode::System.as_str(), move || {
                rc::status(&s)
            })
            .await
        }
    }
}

macro_rules! rc_void_op {
    ($sync_name:ident, $async_name:ident, $func:path) => {
        #[op2]
        fn $sync_name(#[scoped] service: JsInput<StrArg>) -> JsOutcome<()> {
            match service.into_result() {
                Err(e) => JsOutcome(Err(e)),
                Ok(StrArg(s)) => JsOutcome::from_res($func(&s)),
            }
        }

        #[op2]
        async fn $async_name(
            state: Rc<RefCell<OpState>>,
            #[scoped] service: JsInput<StrArg>,
        ) -> JsOutcome<()> {
            match service.into_result() {
                Err(e) => JsOutcome(Err(e)),
                Ok(StrArg(s)) => {
                    run_blocking(state, FreeBsdErrorCode::System.as_str(), move || $func(&s)).await
                }
            }
        }
    };
}

rc_void_op!(
    op_vael_freebsd_rc_start_sync,
    op_vael_freebsd_rc_start,
    rc::start
);
rc_void_op!(
    op_vael_freebsd_rc_stop_sync,
    op_vael_freebsd_rc_stop,
    rc::stop
);
rc_void_op!(
    op_vael_freebsd_rc_restart_sync,
    op_vael_freebsd_rc_restart,
    rc::restart
);
rc_void_op!(
    op_vael_freebsd_rc_reload_sync,
    op_vael_freebsd_rc_reload,
    rc::reload
);
rc_void_op!(
    op_vael_freebsd_rc_enable_sync,
    op_vael_freebsd_rc_enable,
    rc::enable
);
rc_void_op!(
    op_vael_freebsd_rc_disable_sync,
    op_vael_freebsd_rc_disable,
    rc::disable
);

#[op2]
fn op_vael_freebsd_rc_rcvar_sync(#[scoped] service: JsInput<StrArg>) -> JsOutcome<Vec<RcVarEntry>> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => JsOutcome::from_res(rc::rcvar(&s)),
    }
}

#[op2]
async fn op_vael_freebsd_rc_rcvar(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
) -> JsOutcome<Vec<RcVarEntry>> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => {
            run_blocking(state, FreeBsdErrorCode::System.as_str(), move || {
                rc::rcvar(&s)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_freebsd_rc_get_sysrc_sync(#[scoped] key: JsInput<StrArg>) -> JsOutcome<Option<String>> {
    match key.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(k)) => JsOutcome::from_res(rc::get_sysrc(&k)),
    }
}

#[op2]
async fn op_vael_freebsd_rc_get_sysrc(
    state: Rc<RefCell<OpState>>,
    #[scoped] key: JsInput<StrArg>,
) -> JsOutcome<Option<String>> {
    match key.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(k)) => {
            run_blocking(state, FreeBsdErrorCode::System.as_str(), move || {
                rc::get_sysrc(&k)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_freebsd_rc_set_sysrc_sync(
    #[scoped] key: JsInput<StrArg>,
    #[scoped] value: JsInput<StrArg>,
) -> JsOutcome<()> {
    let k = match key.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let v = match value.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(rc::set_sysrc(&k, &v))
}

#[op2]
async fn op_vael_freebsd_rc_set_sysrc(
    state: Rc<RefCell<OpState>>,
    #[scoped] key: JsInput<StrArg>,
    #[scoped] value: JsInput<StrArg>,
) -> JsOutcome<()> {
    let k = match key.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let v = match value.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, FreeBsdErrorCode::System.as_str(), move || {
        rc::set_sysrc(&k, &v)
    })
    .await
}

#[op2]
fn op_vael_freebsd_rc_parse_list(#[scoped] text: JsInput<StrArg>) -> JsOutcome<Vec<String>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(t)) => JsOutcome(Ok(rc::parse_service_list(&t))),
    }
}

#[op2]
fn op_vael_freebsd_rc_parse_status(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] exit_code: JsInput<I32Arg>,
    #[scoped] stdout: JsInput<StrArg>,
    #[scoped] stderr: JsInput<StrArg>,
) -> JsOutcome<RcServiceStatus> {
    let s = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(v)) => v,
    };
    let ec = match exit_code.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(I32Arg(v)) => v,
    };
    let out = match stdout.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(v)) => v,
    };
    let err = match stderr.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(v)) => v,
    };
    JsOutcome(Ok(rc::parse_service_status(&s, ec, &out, &err)))
}

#[op2]
fn op_vael_freebsd_rc_parse_rcvar(#[scoped] text: JsInput<StrArg>) -> JsOutcome<Vec<RcVarEntry>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(t)) => JsOutcome(Ok(rc::parse_rcvar(&t))),
    }
}

deno_core::extension!(
    vaeljs_freebsd,
    ops = [
        op_vael_freebsd_jails_is_available,
        op_vael_freebsd_jails_is_jailed,
        op_vael_freebsd_jails_current_jid,
        op_vael_freebsd_jails_list_sync,
        op_vael_freebsd_jails_list,
        op_vael_freebsd_jails_get_sync,
        op_vael_freebsd_jails_get,
        op_vael_freebsd_jails_parse,
        op_vael_freebsd_rc_is_available,
        op_vael_freebsd_rc_list_sync,
        op_vael_freebsd_rc_list,
        op_vael_freebsd_rc_status_sync,
        op_vael_freebsd_rc_status,
        op_vael_freebsd_rc_start_sync,
        op_vael_freebsd_rc_start,
        op_vael_freebsd_rc_stop_sync,
        op_vael_freebsd_rc_stop,
        op_vael_freebsd_rc_restart_sync,
        op_vael_freebsd_rc_restart,
        op_vael_freebsd_rc_reload_sync,
        op_vael_freebsd_rc_reload,
        op_vael_freebsd_rc_enable_sync,
        op_vael_freebsd_rc_enable,
        op_vael_freebsd_rc_disable_sync,
        op_vael_freebsd_rc_disable,
        op_vael_freebsd_rc_rcvar_sync,
        op_vael_freebsd_rc_rcvar,
        op_vael_freebsd_rc_get_sysrc_sync,
        op_vael_freebsd_rc_get_sysrc,
        op_vael_freebsd_rc_set_sysrc_sync,
        op_vael_freebsd_rc_set_sysrc,
        op_vael_freebsd_rc_parse_list,
        op_vael_freebsd_rc_parse_status,
        op_vael_freebsd_rc_parse_rcvar,
    ],
    state = |state| {
        state.put(PlatformOsState::capture());
    },
    docs = "FreeBSD host & parser ops behind `vael:freebsd/jails` and `vael:freebsd/rc`."
);
