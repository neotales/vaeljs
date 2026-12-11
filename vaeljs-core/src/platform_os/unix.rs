//! V8 ops for `vael:unix/user`, `vael:unix/signals`, and `vael:unix/rlimit`.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::unix::rlimit::{self, RLimit, Resource};
use vaeljs_std::unix::signals::{self, KillOptions, Signal};
use vaeljs_std::unix::user::{self, GroupEntry, LookupKey, PasswdEntry};
use vaeljs_std::unix::{UnixError, UnixErrorCode};

use super::{
    BindingError, JsInput, JsOutcome, MAX_SAFE_INTEGER_F64, MAX_STRING_ARG_BYTES, ParseV8Input,
    PlatformOsState, StrArg, ToV8Payload, freeze_str_array, freeze_val, null_obj, parse_options_v8,
    read_bool, read_int_range, read_str, run_blocking, set_opt_str, set_str, set_u64_num,
};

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

impl ParseV8Input for OwnedLookupKey {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_number() {
            let n = read_int_range(
                scope,
                val,
                0,
                i64::from(u32::MAX),
                "idOrName must be a number or string",
                "numeric UID/GID is out of range (0..=4294967295)",
            )?;
            Ok(Self::Id(n as u32))
        } else if val.is_string() {
            let s = read_str(
                scope,
                val,
                "idOrName must be a number or string",
                MAX_STRING_ARG_BYTES,
            )?;
            Ok(Self::Name(s))
        } else {
            Err(BindingError::Type("idOrName must be a number or string"))
        }
    }
}

struct OptU32Arg(Option<u32>);
impl ParseV8Input for OptU32Arg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_undefined() {
            Ok(Self(None))
        } else {
            let n = read_int_range(
                scope,
                val,
                0,
                i64::from(u32::MAX),
                "mask must be a number",
                "mask is out of range",
            )?;
            Ok(Self(Some(n as u32)))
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
            "pidOrPgid must be a number",
            "pidOrPgid must be a 32-bit signed integer",
        )?;
        Ok(Self(n as i32))
    }
}

struct KillOptionsArg(KillOptions);
impl ParseV8Input for KillOptionsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut opts = KillOptions::default();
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
                    "allowBroadcast" => {
                        opts.allow_broadcast =
                            read_bool(scope, v, "allowBroadcast must be a boolean")?;
                    }
                    _ => return Err(BindingError::Type("unknown property in KillOptions")),
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
    }
}

struct ResourceArg(Result<Resource, UnixError>);
impl ParseV8Input for ResourceArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let name = read_str(scope, val, "resource must be a string", 128)?;
        Ok(Self(Resource::from_name(&name).ok_or(
            UnixError::InvalidInput("unrecognized rlimit resource"),
        )))
    }
}

struct OptLimitArg(Option<u64>);
impl ParseV8Input for OptLimitArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_null() {
            Ok(Self(None))
        } else if val.is_number() {
            let n = read_int_range(
                scope,
                val,
                0,
                MAX_SAFE_INTEGER_F64 as i64,
                "limit must be a number or null",
                "limit must be a non-negative safe integer",
            )?;
            Ok(Self(Some(n as u64)))
        } else {
            Err(BindingError::Type("limit must be a number or null"))
        }
    }
}

impl ToV8Payload for Option<PasswdEntry> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            None => v8::null(scope).into(),
            Some(entry) => {
                let obj = null_obj(scope);
                set_str(scope, obj, "name", &entry.name);
                set_u64_num(scope, obj, "uid", u64::from(entry.uid));
                set_u64_num(scope, obj, "gid", u64::from(entry.gid));
                set_opt_str(scope, obj, "gecos", entry.gecos.as_deref());
                set_str(scope, obj, "dir", &entry.dir);
                set_str(scope, obj, "shell", &entry.shell);
                freeze_val(scope, obj)
            }
        })
    }
}

impl ToV8Payload for Option<GroupEntry> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            None => v8::null(scope).into(),
            Some(entry) => {
                let obj = null_obj(scope);
                set_str(scope, obj, "name", &entry.name);
                set_u64_num(scope, obj, "gid", u64::from(entry.gid));
                let members = freeze_str_array(scope, &entry.members);
                super::set_prop(scope, obj, "members", members);
                freeze_val(scope, obj)
            }
        })
    }
}

impl ToV8Payload for RLimit {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let obj = null_obj(scope);
        super::set_opt_u64_num(scope, obj, "soft", self.soft);
        super::set_opt_u64_num(scope, obj, "hard", self.hard);
        Ok(freeze_val(scope, obj))
    }
}

fn parse_signal(name: &str) -> Result<Signal, UnixError> {
    Signal::from_name(name).ok_or(UnixError::InvalidInput("unrecognized POSIX signal name"))
}

// ---------- vael:unix/user ----------

#[op2(fast)]
fn op_vael_unix_user_is_available() -> bool {
    user::is_available()
}

#[op2]
fn op_vael_unix_user_uid() -> JsOutcome<u32> {
    JsOutcome::from_res(user::uid())
}

#[op2]
fn op_vael_unix_user_euid() -> JsOutcome<u32> {
    JsOutcome::from_res(user::euid())
}

#[op2]
fn op_vael_unix_user_gid() -> JsOutcome<u32> {
    JsOutcome::from_res(user::gid())
}

#[op2]
fn op_vael_unix_user_egid() -> JsOutcome<u32> {
    JsOutcome::from_res(user::egid())
}

#[op2]
fn op_vael_unix_user_groups_sync() -> JsOutcome<Vec<u32>> {
    JsOutcome::from_res(user::groups())
}

#[op2]
async fn op_vael_unix_user_groups(state: Rc<RefCell<OpState>>) -> JsOutcome<Vec<u32>> {
    run_blocking(state, UnixErrorCode::System.as_str(), user::groups).await
}

#[op2]
fn op_vael_unix_user_get_passwd_sync(
    #[scoped] key: JsInput<OwnedLookupKey>,
) -> JsOutcome<Option<PasswdEntry>> {
    match key.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(k) => JsOutcome::from_res(user::get_passwd(k.as_ref())),
    }
}

#[op2]
async fn op_vael_unix_user_get_passwd(
    state: Rc<RefCell<OpState>>,
    #[scoped] key: JsInput<OwnedLookupKey>,
) -> JsOutcome<Option<PasswdEntry>> {
    match key.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(k) => {
            run_blocking(state, UnixErrorCode::System.as_str(), move || {
                user::get_passwd(k.as_ref())
            })
            .await
        }
    }
}

#[op2]
fn op_vael_unix_user_get_group_sync(
    #[scoped] key: JsInput<OwnedLookupKey>,
) -> JsOutcome<Option<GroupEntry>> {
    match key.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(k) => JsOutcome::from_res(user::get_group(k.as_ref())),
    }
}

#[op2]
async fn op_vael_unix_user_get_group(
    state: Rc<RefCell<OpState>>,
    #[scoped] key: JsInput<OwnedLookupKey>,
) -> JsOutcome<Option<GroupEntry>> {
    match key.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(k) => {
            run_blocking(state, UnixErrorCode::System.as_str(), move || {
                user::get_group(k.as_ref())
            })
            .await
        }
    }
}

#[op2]
fn op_vael_unix_user_umask(#[scoped] mask: JsInput<OptU32Arg>) -> JsOutcome<u32> {
    match mask.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(OptU32Arg(m)) => JsOutcome::from_res(user::umask_for_role(crate::fs::is_worker(), m)),
    }
}

// ---------- vael:unix/signals ----------

#[op2(fast)]
fn op_vael_unix_signals_is_available() -> bool {
    signals::is_available()
}

#[op2]
fn op_vael_unix_signals_list() -> JsOutcome<Vec<String>> {
    let names = Signal::all()
        .iter()
        .map(|s| s.as_str().to_owned())
        .collect();
    JsOutcome(Ok(names))
}

#[op2]
fn op_vael_unix_signals_number(#[scoped] signal: JsInput<StrArg>) -> JsOutcome<i32> {
    match signal.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(name)) => JsOutcome::from_res(parse_signal(&name).and_then(Signal::number)),
    }
}

#[op2]
fn op_vael_unix_signals_kill(
    #[scoped] pid_or_pgid: JsInput<I32Arg>,
    #[scoped] signal: JsInput<StrArg>,
    #[scoped] options: JsInput<KillOptionsArg>,
) -> JsOutcome<()> {
    let pid = match pid_or_pgid.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(I32Arg(p)) => p,
    };
    let name = match signal.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KillOptionsArg(o)) => o,
    };
    JsOutcome::from_res(
        parse_signal(&name).and_then(|sig| signals::kill_with_options(pid, sig, opts)),
    )
}

#[op2]
fn op_vael_unix_signals_raise(#[scoped] signal: JsInput<StrArg>) -> JsOutcome<()> {
    match signal.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(name)) => JsOutcome::from_res(parse_signal(&name).and_then(signals::raise)),
    }
}

// ---------- vael:unix/rlimit ----------

#[op2(fast)]
fn op_vael_unix_rlimit_is_available() -> bool {
    rlimit::is_available()
}

#[op2]
fn op_vael_unix_rlimit_get(#[scoped] resource: JsInput<ResourceArg>) -> JsOutcome<RLimit> {
    match resource.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(ResourceArg(res)) => JsOutcome::from_res(res.and_then(rlimit::get)),
    }
}

#[op2]
fn op_vael_unix_rlimit_set(
    #[scoped] resource: JsInput<ResourceArg>,
    #[scoped] soft: JsInput<OptLimitArg>,
    #[scoped] hard: JsInput<OptLimitArg>,
) -> JsOutcome<()> {
    let res = match resource.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(ResourceArg(r)) => r,
    };
    let soft_val = match soft.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptLimitArg(v)) => v,
    };
    let hard_val = match hard.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptLimitArg(v)) => v,
    };
    JsOutcome::from_res(res.and_then(|r| rlimit::set(r, soft_val, hard_val)))
}

deno_core::extension!(
    vaeljs_unix,
    ops = [
        op_vael_unix_user_is_available,
        op_vael_unix_user_uid,
        op_vael_unix_user_euid,
        op_vael_unix_user_gid,
        op_vael_unix_user_egid,
        op_vael_unix_user_groups_sync,
        op_vael_unix_user_groups,
        op_vael_unix_user_get_passwd_sync,
        op_vael_unix_user_get_passwd,
        op_vael_unix_user_get_group_sync,
        op_vael_unix_user_get_group,
        op_vael_unix_user_umask,
        op_vael_unix_signals_is_available,
        op_vael_unix_signals_list,
        op_vael_unix_signals_number,
        op_vael_unix_signals_kill,
        op_vael_unix_signals_raise,
        op_vael_unix_rlimit_is_available,
        op_vael_unix_rlimit_get,
        op_vael_unix_rlimit_set,
    ],
    state = |state| {
        state.put(PlatformOsState::capture());
    },
    docs = "Unix POSIX ops behind `vael:unix/user`, `vael:unix/signals`, and `vael:unix/rlimit`."
);
